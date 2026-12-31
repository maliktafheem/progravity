//! Tool admission policy, permission modes, and mode notes for Gemini turns.
use super::*;

/// The user's choice of what Gemini may do in a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    /// Look only: list and read files, update the plan.
    Plan,
    /// Ask before every change, command or input to a running command.
    Ask,
    /// Checkpoint and apply file edits automatically. Other gated calls still ask.
    #[serde(rename = "accept_edits")]
    AcceptEdits,
    /// Run automatically, with approval for hard-to-undo or unclassifiable commands.
    Auto,
    /// All tool actions without approval.
    #[serde(rename = "full_access")]
    FullAccess,
}

impl Permission {
    /// Plan < Ask first < Accept edits < Auto < Full access.
    pub(crate) fn rank(self) -> u8 {
        match self { Self::Plan => 0, Self::Ask => 1, Self::AcceptEdits => 2, Self::Auto => 3, Self::FullAccess => 4 }
    }
    pub(crate) fn label(self) -> &'static str {
        match self { Self::Plan => "Plan", Self::Ask => "Ask first", Self::AcceptEdits => "Accept edits", Self::Auto => "Auto", Self::FullAccess => "Full access" }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Policy { Allow, Ask, Deny, RuleDenied(String) }

/// The one table of what each mode lets a tool do.
/// The note a reply gets when Gemini answered only with its own error text. Harness² runs retry
/// such a step later instead of failing (harness.rs).
pub(crate) const GEMINI_GAVE_UP: &str = "Gemini returned an error without an answer.";

/// How a turn's error starts when Gemini's usage limit ended it. Queues, subagents and Harness² runs wait
/// for the reset on it.
pub(crate) const USAGE_LIMIT: &str = "Gemini usage limit: ";

pub(super) fn policy(p: Permission, tool: &str, args: &Value) -> Policy {
    if tool == "look_again" { return if p == Permission::Plan { Policy::Deny } else { Policy::Allow }; }
    // Full access means everything; every other mode asks for each screenshot.
    if tool == "screenshot" { return if p == Permission::FullAccess { Policy::Allow } else { Policy::Ask }; }
    if tool == "run_action" { return action_policy(p, false); }
    if global_note(tool, args) { return if p == Permission::FullAccess { Policy::Allow } else { Policy::Ask }; }
    // Without a path generate_image only makes and shows an image, as a look only reads.
    if matches!(tool, "generate_image" | "generate_video" | "generate_music") && args.get("path").is_none() { return Policy::Allow; }
    if matches!(tool, "mcp_list_tools" | "mcp_call") {
        return match p {
            Permission::Plan => Policy::Deny,
            Permission::FullAccess => Policy::Allow,
            _ => Policy::Ask,
        };
    }
    match p {
        Permission::Auto if shell_approval(tool, args) => Policy::Ask,
        Permission::Auto | Permission::FullAccess => Policy::Allow,
        Permission::AcceptEdits if matches!(tool, "write_file" | "edit_file" | "edit_many_files" | "delete_file" | "move_file" | "save_image" | "generate_image" | "generate_video" | "generate_music" | "deep_research") => Policy::Allow,
        // Its plan card is the approval: the user starts, changes or cancels it there (research.rs).
        Permission::Ask if tool == "deep_research" => Policy::Allow,
        // A subagent works in the parent's mode, so starting or waiting for one only looks.
        // A script does nothing itself: each call it makes is decided like any other.
        _ if tools::read_only(tool) || agents::TOOLS.contains(&tool) || matches!(tool, "exit_plan_mode" | "remember" | crate::script::TOOL) => Policy::Allow,
        _ if tool == "web_fetch" => Policy::Ask,
        Permission::Plan => Policy::Deny,
        Permission::Ask | Permission::AcceptEdits => Policy::Ask,
    }
}

/// A memory note that Gemini reads in every project from then on, so one it wrote on its own, or because a
/// file or page told it to, would reach work it has nothing to do with. The user sees it first.
/// One that Gemini only offers is not saved: Keep under the reply is the user's yes.
pub(super) fn global_note(tool: &str, args: &Value) -> bool { tool == "remember" && args["scope"] != "project" && !crate::agent_files::suggests(args).unwrap_or(false) }

pub(super) fn action_policy(permission: Permission, granted: bool) -> Policy {
    match permission {
        Permission::Plan => Policy::Deny,
        Permission::FullAccess => Policy::Allow,
        _ if granted => Policy::Allow,
        _ => Policy::Ask,
    }
}

pub(super) fn policy_with_rules(rules: &crate::permissions::Rules, mode: Permission, tool: &str, args: &Value) -> Policy {
    // An edit of several files that makes new ones is a write too, for the rules about either.
    let writes = tools::changes::makes_files(tool, args);
    if let Some(pattern) = rules.deny(tool, args) {
        return Policy::RuleDenied(pattern.to_owned());
    }
    let base = policy(mode, tool, args);
    if mode != Permission::Plan && tool != "screenshot" && !global_note(tool, args) && base == Policy::Ask && rules.allows(tool, args)
        && (!writes || rules.allows("write_file", args)) {
        return Policy::Allow;
    }
    base
}

/// The owner's local command switch takes precedence over automatic grants and mode changes.
pub(super) fn ask_here(chat: &str, tool: &str) -> bool {
    matches!(tool, "exec_command" | "write_stdin" | "run_action" | "web_fetch" | "screenshot" | "mcp_call" | "mcp_list_tools")
        && crate::connected::has(chat) && !crate::connected::may_answer(chat, tool)
}

pub(super) fn run_policy(r: &Run, tool: &str, args: &Value) -> Policy {
    let rules = crate::permissions::Rules::active(&r.project_id);
    let policy = policy_in_workspace(&rules, r.permission, r.harness, tool, args);
    if policy == Policy::Allow && ask_here(r.worker.as_ref().map_or(&r.chat, |w| &w.parent), tool) { return Policy::Ask; }
    ask_first_uses(policy, &rules, r.permission, (&r.project_id, &r.project), tool, args)
}

pub(super) fn ask_first_uses(policy: Policy, rules: &crate::permissions::Rules, mode: Permission, place: (&str, &std::path::Path), tool: &str, args: &Value) -> Policy {
    if policy == Policy::Allow && !first_uses(rules, mode, place, tool, args).is_empty() { Policy::Ask } else { policy }
}

/// The programs a call would start for the first time in its project: Auto asks about them once, and
/// remembers an Allow. A rule that allows the command goes before.
pub(super) fn first_uses(rules: &crate::permissions::Rules, mode: Permission, (project, root): (&str, &std::path::Path), tool: &str, args: &Value) -> Vec<String> {
    if mode != Permission::Auto || tool != "exec_command" || rules.allows(tool, args) { return vec![]; }
    // What the folder of a command holds counts as the project's own.
    let beside = tools::other_root(project, tool, args).ok().flatten();
    crate::shell::programs::first_uses(args, beside.as_deref().unwrap_or(root), &store::known_programs(project), |command| rules.covers(command))
}

pub(super) fn policy_in_workspace(rules: &crate::permissions::Rules, mode: Permission, harness: bool, tool: &str, args: &Value) -> Policy {
    if harness && harness_refusal(tool, args).is_some() {
        return Policy::Deny;
    }
    policy_with_rules(rules, mode, tool, args)
}

pub(super) fn harness_refusal(tool: &str, args: &Value) -> Option<&'static str> {
    match tool {
        "look_again" => Some("Only user chats can schedule another look."),
        "screenshot" => Some("The desktop is outside the run sandbox. Use project files as evidence."),
        "mcp_list_tools" | "mcp_call" => Some("Local MCP servers are outside the run sandbox. Use project tools or web_fetch."),
        "ask_user" | "step_for_you" | "exit_plan_mode" => Some("This run is unattended. State your assumption and continue."),
        "remember" => Some("Project memory is outside this run. Include the observation in your reply."),
        "list_context_folders" => Some("The run can read only its worktree."),
        _ if tools::MEDIA_EXPERIMENT_TOOLS.contains(&tool) => Some("Run tools cannot use experimental media."),
        "web_fetch" if args.get("question").is_some() => Some("PDF questions use an extra page. Use web_fetch without question for web text."),
        "view_media" | "generate_image" | "generate_video" | "generate_music" => Some("Live media uses an extra page. Work from project text and report any missing evidence."),
        "deep_research" => Some("Deep research runs for many minutes after the reply. Use web_fetch for what the run needs."),
        crate::script::TOOL => Some("A run's evidence is its own calls. Call the tools directly."),
        _ if agents::TOOLS.contains(&tool) => Some("Harness runs cannot start or manage subagents. Complete the work on this page."),
        _ if args.get("context_folder").is_some() => Some("Read paths relative to this run's worktree."),
        _ => None,
    }
}

pub(super) fn rule_refusal(root: &std::path::Path, pattern: &str) -> String {
    let scrubbed = crate::shell::history_scrubber(root)(pattern);
    let label = if has_absolute_path(&scrubbed) || scrubbed.split_whitespace().any(|word| {
        word.trim_start_matches(['=', '"', '\'']).starts_with(['/', '\\'])
    }) { "[private path]" } else { &scrubbed };
    format!("Blocked by permission rule (deny: {label}). Do not try to work around this rule.")
}

pub(super) fn policy_refusal(r: &mut Run, policy: &Policy, tool: &str, decided_with_reason: bool) -> Result<(), String> {
    match policy {
        Policy::RuleDenied(pattern) => {
            r.blocked = true;
            Err(rule_refusal(&r.project, pattern))
        }
        Policy::Deny => {
            r.blocked = true;
            if decided_with_reason { Ok(()) } else { Err(plan_refusal(tool)) }
        }
        _ => Ok(()),
    }
}

pub(super) fn generation_kind(tool: &str) -> Option<&'static str> {
    match tool {
        "generate_image" => Some("image"),
        "generate_video" => Some("video"),
        "generate_music" => Some("music"),
        _ => None,
    }
}

pub(super) fn prepare_admission(
    r: &mut Run, dest: &Dest, tool: &str, args: &Value, arrived: Instant,
) -> Result<(Admit, Policy), String> {
    if r.harness {
        if let Some(reason) = harness_refusal(tool, args).or_else(|| crate::harness::role_refusal(&r.chat, tool)) {
            r.blocked = true;
            return Err(reason.into());
        }
    }
    crate::shell::check_background(tool, args, r.worker.is_some() || r.harness)?;
    tools::other_allowed(&r.project_id, tool, args)?;
    if tool == "remember" && !matches!(args["scope"].as_str(), Some("project" | "global")) {
        return Err("Memory scope must be project or global.".into());
    }
    if tool == "remember" && crate::agent_files::suggests(args)? {
        if r.worker.is_some() { return Err("A subagent cannot suggest a note. Put it in your report.".into()); }
        if !crate::api::settings().suggest_notes { return Err("The user switched suggested notes off. Go on without one.".into()); }
        if r.tools.iter().any(store::offers_note) { return Err("This reply already suggests a note.".into()); }
    }
    let parent = r.worker.as_ref().map_or(&r.chat, |w| &w.parent);
    let local_action = tool == "run_action" && ask_here(parent, tool);
    let makes = if tool == "deep_research" { Some("research") } else { generation_kind(tool) };
    if crate::connected::has(parent) && makes.is_some_and(|kind| r.confirmed_media.as_deref() != Some(kind) && !crate::vision::awaiting_generation(r.turn, &r.chat, tool, args)) {
        return Err("In this app the user starts pictures, videos, music and deep research themselves, with /imagine, /video, /music or /deepresearch, because they cost much of the usage. Say so, and go on without it.".into());
    }
    let mut policy = run_policy(r, tool, args);
    policy_refusal(r, &policy, tool, false)?;
    // Only a blind repeat: once something else has been done since the recovery, the same command checks that.
    let (before, since) = r.tools.split_at(r.trace.recovered_steps.min(r.tools.len()));
    let same = |event: &Value| event["name"] == tool && event["args"]["cmd"].as_str().map(str::trim) == args["cmd"].as_str().map(str::trim)
        && ["workdir", "context_folder"].iter().all(|k| event["args"][k] == args[k]);
    if tool == "exec_command" && before.iter().any(same)
        && !since.iter().any(|e| e["ok"] == true && e["name"].as_str().is_some_and(|n| n != "update_plan" && !tools::read_only(n)))
    {
        return Err("This command already completed before recovery. Use its recorded result.".into());
    }
    // Only the composer can grant one generation. A prompt or project rule cannot grant it.
    let mut collect_only = false;
    if let Some(kind) = generation_kind(tool) {
        if crate::vision::awaiting_generation(r.turn, &r.chat, tool, args) {
            // This exact job was approved before it started. A raced collector may never start a new one.
            collect_only = true;
            policy = Policy::Allow;
        } else if r.worker.is_none() && r.confirmed_media.as_deref() == Some(kind) {
            r.confirmed_media = None;
        } else {
            policy = Policy::Ask;
        }
    } else if tool == "deep_research" { r.confirmed_media = None; }
    let mut admit = Admit { harness: r.harness, project: r.project.clone(), deadline: arrived + ANSWER_WINDOW,
                            dest: dest.clone(), permission_version: r.permission_version, approved: false, collect_only, action: None, replaces: None };
    if tool == "run_action" {
        let name = args["name"].as_str().filter(|_| args.as_object().is_some_and(|o| o.len() == 1))
            .ok_or("Supply only the project action name.")?;
        let action = crate::actions::prepare(r.project_id.clone(), &r.project, name)?;
        policy_refusal(r, &run_policy(r, tool, action.preview()), tool, false)?;
        let approval = if r.permission == Permission::FullAccess { crate::actions::Approval::FullAccess }
            else if action.granted() { crate::actions::Approval::Granted }
            else { crate::actions::Approval::Once(r.permission_version) };
        if action_policy(r.permission, action.granted()) == Policy::Allow && !local_action { policy = Policy::Allow; }
        admit.action = Some((action, approval));
    }
    Ok((admit, policy))
}

pub(super) fn shell_approval(tool: &str, args: &Value) -> bool {
    match tool {
        "exec_command" => crate::shell::asks::call_needs_approval(args),
        // Each call can complete a partial command or confirm a destructive action.
        // Only a typed kill flag makes the actual call ignore its chars.
        "write_stdin" => args["kill"] != true
            && args.get("chars").is_some_and(|chars| chars.as_str() != Some("")),
        _ => false,
    }
}

pub(super) fn plan_refusal(tool: &str) -> String {
    format!("Plan mode blocked {tool}. You can use {}, web_fetch or screenshot with approval, and generate_image, generate_video or generate_music without path for an image, video or music the user asked for. Investigate with those, then submit the final plan with exit_plan_mode.", tools::READ_ONLY.join(", "))
}

pub(super) const PLAN_NOTE: &str = "(Plan mode: investigate with read-only tools (list, search and read project files). If the task needs changes, submit your final plan using exit_plan_mode; if it is a question or a review, just answer. Web research with web_fetch, screen capture with screenshot and a memory note for every project (remember, scope global) require user approval for each request. An image, video or music the user asks for can still be made with generate_image, generate_video or generate_music without path, to show only. Use ask_user if you need clarification. Do not try to change files or run commands while in Plan mode.)";

/// Google names our tools `custom_mcp__` and 48 hex digits, with the time of linking in them, so the names of the four
/// entries look alike and all four are in front of Gemini. It mixed them up in 2 of about 260 replies, with the same
/// wrong digit, and believed Google's answer that the function does not exist (live 2026-12-27). The name right in
/// the message is there to copy, and Gemini mends a wrong one by itself.
pub(super) fn names_note(connector_id: &str) -> String {
    format!("(Your Progravity tools are the functions named exactly {connector_id}:<tool>. If a call is answered with \"do not exist\", its name was miscopied and the tools still work: call again with this name.)")
}

/// For a chat whose app approves by its own setting, which Progravity cannot see. Ask first only routes every
/// question there; "Ask first" would make Gemini hold back where the app answers by itself.
pub(super) const APP_DECIDES_NOTE: &str = "(The user's app approves your edits, commands and other actions by its own setting, often without asking. Use the tools the task needs and carry the work through; a call it refuses comes back as refused. Commit or push with Git only when the user asks.)";

pub(super) fn chat_mode_note(chat: &str, permission: Permission, worker: bool) -> &'static str {
    if permission == Permission::Ask && !worker && crate::connected::decides(chat) { APP_DECIDES_NOTE } else { mode_note(permission, worker) }
}

pub(super) fn mode_note(permission: Permission, worker: bool) -> &'static str {
    match permission {
        Permission::Plan if worker => "(Plan mode: investigate with read-only tools and return your findings to the parent. Web fetches, screenshots and global memory notes require user approval.)",
        Permission::Plan => PLAN_NOTE,
        Permission::Ask => "(Ask first mode: read project files freely. The app asks before edits, shell commands, web fetches, screenshots, global memory notes and other MCP servers' tools. Project actions require a current grant or approval.)",
        Permission::AcceptEdits => "(Accept edits mode: read project files and change or create them freely (edit_file, write_file, save_image and deep_research). Media generation needs user confirmation. The app asks before shell commands, web fetches, screenshots, global memory notes and other MCP servers' tools. Project actions require a current grant or approval.)",
        Permission::Auto if worker => "(Auto mode: the app asks before screenshots, global memory notes, other MCP servers' tools, and shell commands that may delete or overwrite files, discard Git changes, push, publish, deploy, install software, change system or Git settings, touch .env, keys, cloud logins, .git, .progravity, hooks, MCP settings or .agents/ignore, or have unclear effects, and once before a program that is new to this project. Command input also asks. Do not run a script or program you know would do those things: say in your reply what it needs. Project actions require a current grant or approval.)",
        Permission::Auto => "(Auto mode: the app asks before screenshots, global memory notes, other MCP servers' tools, and shell commands that may delete or overwrite files, discard Git changes, push, publish, deploy, install software, change system or Git settings, touch .env, keys, cloud logins, .git, .progravity, hooks, MCP settings or .agents/ignore, or have unclear effects, and once before a program that is new to this project. Command input also asks. Ask with ask_user before using exec_command for a script or program you know would do those things. Project actions require a current grant or approval.)",
        Permission::FullAccess => "(Full access mode: project tools and screenshots run without app approval. Media generation needs user confirmation. Commit or push with Git only when the user asks.)",
    }
}

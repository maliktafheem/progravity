//! The main chat of a project: the one conversation where the user opens it, with the project's goal on top. Gemini
//! answers small things there itself and hands real work to subagents (agents.rs) without being asked to. Everything
//! else about it is an ordinary chat, and the project's other chats stay as they are.
//!
//! The project names its main chat (`store::Project::main_chat`). What the chat's Gemini conversation was told about
//! it is kept with the chat (`store::Chat::main_told`), so a changed goal goes along with the next message, and a new
//! conversation hears everything again.
use crate::store::{self, Chat, ChatSummary, Project};

/// Longer than this is no goal but a brief, which belongs into a message.
const MAX_GOAL: usize = 300;
/// Changes with [`ROLE`], so that a conversation that knows an older one gets the new one.
const VERSION: u32 = 1;

const ROLE: &str = "(Progravity: this is the project's main conversation. The user opens the project here and follows all of it from here.
- Answer questions and do small tasks here yourself.
- For real work, which takes many steps or much reading or has parts that can go side by side, use start_agent without being asked to: one task each, a name the user understands, and all it needs to know in its brief. Then end your reply, so that the user can go on talking with you here.
- For a big job, more than three subagents or work that takes long, call propose_agents with the whole list instead. The user presses Start.
- When subagents report, say in a line or two what came out and what is next. Leave their long reports in their own chats.
- Before a choice that changes the result, ask the user.)\n";
const NO_LONGER: &str = "(Progravity: this is no longer the project's main conversation. Start subagents only when the user asks for them or for parallel work.)\n";

fn goal_line(goal: &str) -> String {
    format!("(The user's goal for this project: \"{goal}\". Judge by it what matters now, and say when something works against it.)\n")
}

/// What a conversation knows once it has the role and `goal`.
fn told(goal: Option<&str>) -> String { format!("{VERSION}:{}", goal.unwrap_or_default()) }

/// What goes along with the next message of `chat` about its place in `project`, and what its conversation knows
/// then. `fresh`: the message starts a new Gemini conversation.
pub(crate) fn note(chat: Option<&Chat>, project: &Project, fresh: bool) -> (Option<String>, Option<String>) {
    let Some(chat) = chat else { return (None, None) };
    let before = chat.main_told.as_deref().filter(|_| !fresh);
    if store::main_chat(&project.id).as_deref() != Some(chat.id.as_str()) {
        return (before.map(|_| NO_LONGER.into()), None);
    }
    let goal = project.goal.as_deref();
    let now = told(goal);
    let text = match (before, goal) {
        (Some(before), _) if before == now => None,
        // It knows its role, and only the goal is new.
        (Some(before), goal) if before.starts_with(&told(None)) =>
            Some(goal.map_or_else(|| "(The user took the goal of this project away. None stands now.)\n".into(), goal_line)),
        (_, goal) => Some(format!("{ROLE}{}", goal.map(goal_line).unwrap_or_default())),
    };
    (text, Some(now))
}

/// The project's main chat. The first time it is made, empty and with nothing sent.
#[tauri::command(async)]
pub fn project_main(app: tauri::AppHandle, webview: tauri::Webview, project: String) -> Result<ChatSummary, String> {
    crate::attach::main_only(&webview)?;
    store::open_main_chat(&project, &crate::accounts::active_id(&app))
}

/// Make `chat` the main chat of its project, or none (the chats themselves stay).
#[tauri::command(async)]
pub fn project_main_set(webview: tauri::Webview, project: String, chat: Option<String>) -> Result<Project, String> {
    crate::attach::main_only(&webview)?;
    store::set_main_chat(&project, chat.as_deref())
}

#[tauri::command(async)]
pub fn project_goal(webview: tauri::Webview, project: String, goal: String) -> Result<Project, String> {
    crate::attach::main_only(&webview)?;
    set_goal(&project, &goal)
}

fn set_goal(project: &str, goal: &str) -> Result<Project, String> {
    // One line, without what could end the quotes it stands in.
    let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ").replace('"', "'");
    if goal.chars().count() > MAX_GOAL { return Err(format!("Keep the goal within {MAX_GOAL} characters. Details fit better in a message.")); }
    store::set_project_goal(project, (!goal.is_empty()).then_some(goal))
}

#[cfg(test)]
pub(crate) fn test_goal(project: &str, goal: &str) { set_goal(project, goal).unwrap(); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_hears_its_role_once_and_each_change_of_the_goal() {
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let project = store::add_project(dir.path().display().to_string());
        let main = store::open_main_chat(&project.id, "a").unwrap();
        assert_eq!((main.title.as_str(), store::open_main_chat(&project.id, "a").unwrap().id), ("Main chat", main.id.clone()), "opened again, it is the same");
        let see = |fresh| { let chat = store::chat(&main.id).unwrap(); note(Some(&chat), &store::project(&project.id).unwrap(), fresh) };
        let hears = |known: Option<String>| store::update_chat_atomic(&main.id, |c| { c.main_told = known; Ok(()) }).unwrap();

        let (text, known) = see(true);
        assert!(text.unwrap().starts_with(ROLE));
        hears(known);
        assert_eq!(see(false).0, None, "it knows");
        assert!(see(true).0.unwrap().starts_with(ROLE), "a new conversation does not");
        set_goal(&project.id, " Get the \"shop\"\n ready for launch ").unwrap();
        let (text, known) = see(false);
        assert_eq!(text.as_deref(), Some(goal_line("Get the 'shop' ready for launch").as_str()), "only what is new");
        hears(known);
        assert_eq!(see(false).0, None);
        set_goal(&project.id, "").unwrap();
        assert!(see(false).0.unwrap().contains("took the goal"));
        assert!(set_goal(&project.id, &"x".repeat(301)).err().unwrap().contains("300"));

        // Another chat takes its place, or none does.
        let other = store::open_main_chat(&project.id, "a").unwrap();
        assert_eq!(other.id, main.id);
        store::set_main_chat(&project.id, None).unwrap();
        assert_eq!(see(false), (Some(NO_LONGER.into()), None));
        assert_eq!(see(true), (None, None), "a new conversation never knew");
        let next = store::open_main_chat(&project.id, "a").unwrap();
        assert_ne!(next.id, main.id);
        store::set_main_chat(&project.id, Some(&main.id)).unwrap();
        assert!(store::set_main_chat(&project.id, Some("nothing")).err().unwrap().contains("no longer"));
        // The bin and the archive leave the project without one, until it comes back.
        store::organize_chat(&main.id, |c| { c.archived = true; Ok(()) }).unwrap();
        assert_eq!(store::main_chat(&project.id), None);
        store::organize_chat(&main.id, |c| { c.archived = false; Ok(()) }).unwrap();
        assert_eq!(store::main_chat(&project.id).as_deref(), Some(main.id.as_str()));
        assert_eq!((store::title_alone(&main.id), store::title_alone(&next.id).as_deref()), (Some(project.name), Some("Main chat")), "a notification names the project");
    }
}

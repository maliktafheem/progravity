//! The script's side: JavaScript in QuickJS, in a process of its own that has no files, no network and no programs.
//! All it can do is compute, and ask the app for a tool call: one JSON line out, one line back.
use rquickjs::{context::EvalOptions, promise::PromiseState, Context, Ctx, Function, Object, Promise, Runtime, Value as Js};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{cell::RefCell, io::{self, BufRead, Write}, rc::Rc, sync::{atomic::{AtomicU64, Ordering}, Arc}, time::{Duration, Instant}};

/// The first argument of a Progravity that is only this.
pub(super) const ARGUMENT: &str = "--script-engine";
/// Time for computing. The tool calls do not count.
const COMPUTE: Duration = Duration::from_secs(30);
const HEAP: usize = 256 * 1024 * 1024;
const PROCESS: usize = 2 * HEAP;
const STACK: usize = 4 * 1024 * 1024;
const PRINTED: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Start { pub code: String, pub names: Vec<String> }

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Said {
    Call { id: u32, name: String, args: Map<String, Value> },
    /// `value`: what the last line came to.
    Done { value: Value, printed: String },
    Failed { error: String, printed: String },
}

/// What a tool call came to. An error is an exception that the script can catch.
#[derive(Serialize, Deserialize)]
pub(super) struct Answer { pub id: u32, pub result: Result<Value, String> }

/// True: this process was the engine of a script, and the script has ended.
pub(crate) fn ran() -> bool {
    if std::env::args_os().nth(1).is_none_or(|a| a != ARGUMENT) { return false; }
    if let Err(e) = limit() { eprintln!("limit: {e}"); return true; } // Without its limits it does not run at all.
    // The main thread of a Windows program has a stack of 1 MB.
    let _ = std::thread::Builder::new().stack_size(4 * STACK).spawn(|| run(io::stdin().lock(), io::stdout().lock())).map(|t| t.join());
    true
}

/// The rest of this process gets so much memory and can start no other one.
#[cfg(windows)]
fn limit() -> io::Result<()> {
    use windows::{core::PCWSTR, Win32::System::{JobObjects::*, Threading::GetCurrentProcess}};
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION { ProcessMemoryLimit: PROCESS, ..Default::default() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    // Never closed: the job lasts as long as the process.
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)?;
        AssignProcessToJobObject(job, GetCurrentProcess())?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn limit() -> io::Result<()> {
    // Data, not addresses: the libraries of the app's window take gigabytes of those.
    let most = libc::rlimit { rlim_cur: PROCESS as _, rlim_max: PROCESS as _ };
    if unsafe { libc::setrlimit(libc::RLIMIT_DATA, &most) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Gives the script its functions, and Rust the few it needs: `settle` a call, how many are `open`, and `all` that a
/// script comes to as JSON, with the results of calls it did not wait for.
const APP: &str = r#"(names, call, print) => {
  const open = new Map(), stringify = JSON.stringify, parse = JSON.parse;
  let last = 0;
  const plain = (_, v) => v instanceof Map ? Object.fromEntries(v) : v instanceof Set ? [...v] : typeof v === 'bigint' ? String(v)
    : v instanceof Error ? String(v) : typeof v === 'function' ? '[function]' : v;
  const text = v => typeof v === 'string' ? v : stringify(v, plain) ?? String(v);
  const whole = async v => {
    v = await v;
    if (Array.isArray(v)) return Promise.all(v.map(whole));
    if (v && Object.getPrototypeOf(v) === Object.prototype) return Object.fromEntries(await Promise.all(Object.entries(v).map(async ([k, x]) => [k, await whole(x)])));
    return v;
  };
  for (const name of names) globalThis[name] = function (args = {}, ...more) {
    // Made here, so that it names the line of the call.
    const error = new Error();
    return new Promise((yes, no) => {
      if (more.length || typeof args !== 'object' || !args || Array.isArray(args)) { error.message = `${name} takes one object with its arguments by name.`; no(error); return; }
      open.set(++last, [yes, no, error]);
      call(last, name, stringify(args));
    });
  };
  const log = (...all) => print(all.map(text).join(' ') + '\n');
  globalThis.console = { log, info: log, warn: log, error: log, debug: log };
  return {
    settle(id, ok, said) {
      const [yes, no, error] = open.get(id);
      open.delete(id);
      if (ok) yes(parse(said)); else { error.message = said; no(error); }
    },
    open: () => open.size,
    all: async (script, wrapped) => stringify(await whole(wrapped ? script : (await script).value), plain) ?? 'null',
    explain(e) {
      if (!(e instanceof Error)) return text(e);
      const lines = String(e.stack ?? '').split('\n').filter(l => l.includes('script.js'));
      return [`${e.name}: ${e.message}`, ...lines.slice(0, 5).map(l => '  ' + l.trim())].join('\n');
    },
  };
}"#;

/// The whole life of an engine: one script. Ends early when the app closes its side.
pub(super) fn run(mut input: impl BufRead, output: impl Write + 'static) -> io::Result<()> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    let Start { code, names } = serde_json::from_str(&line)?;
    let output = Rc::new(RefCell::new(output));
    let say = |said: &Said| -> io::Result<()> { write(&mut *output.borrow_mut(), said) };
    let printed = Rc::new(RefCell::new(String::new()));

    // While it waits for the app, the clock stands still.
    let (started, waited) = (Instant::now(), Arc::new(AtomicU64::new(0)));
    let out_of_time = { let waited = waited.clone(); move || started.elapsed() > COMPUTE + Duration::from_millis(waited.load(Ordering::Relaxed)) };
    let hear = |input: &mut dyn BufRead, line: &mut String| -> io::Result<Answer> {
        let since = Instant::now();
        line.clear();
        let read = input.read_line(line)?;
        waited.fetch_add(since.elapsed().as_millis() as u64, Ordering::Relaxed);
        if read == 0 { return Err(io::ErrorKind::UnexpectedEof.into()); }
        Ok(serde_json::from_str(line)?)
    };

    let failed = |error: String| Said::Failed { error, printed: printed.take() };
    let broken = || failed("The script engine could not start.".into());
    let Ok(runtime) = Runtime::new() else { return say(&broken()) };
    runtime.set_memory_limit(HEAP);
    runtime.set_max_stack_size(STACK);
    runtime.set_interrupt_handler(Some(Box::new(out_of_time.clone())));
    let Ok(context) = Context::full(&runtime) else { return say(&broken()) };
    let end = context.with(|ctx| -> io::Result<Said> {
        let print = { let printed = printed.clone(); move |text: String| {
            let mut all = printed.borrow_mut();
            if all.len() < PRINTED {
                let avail = PRINTED - all.len();
                if text.len() <= avail { all.push_str(&text); }
                else { all.push_str(&text[..text.floor_char_boundary(avail)]); }
            }
        } };
        let call = { let output = output.clone(); move |id: u32, name: String, args: String| {
            let args = serde_json::from_str(&args).unwrap_or_default();
            // When the app is gone, the next answer does not come either.
            let _ = write(&mut *output.borrow_mut(), &Said::Call { id, name, args });
        } };
        let Ok(app) = install(&ctx, names, call, print) else { return Ok(broken()) };
        // A thrown value in words. Nothing of the script runs any more once its time is over.
        let why = || {
            let thrown = ctx.catch();
            if out_of_time() { return format!("The script computed for more than {} seconds. Do less in one script.", COMPUTE.as_secs()); }
            app.get::<_, Function>("explain").and_then(|explain| explain.call::<_, String>((thrown,))).unwrap_or_else(|_| "The script ran out of memory or went too deep.".into())
        };
        let options = |promise| { let mut o = EvalOptions::default(); (o.global, o.strict, o.promise, o.filename) = (true, false, promise, Some("script.js".into())); o };
        // `return` outside a function is an error in JavaScript, and models write it all the same.
        let (script, wrapped) = match ctx.eval_with_options::<Js, _>(code.as_str(), options(true)) {
            Ok(script) => (script, false),
            Err(_) => {
                let error = why();
                match ctx.eval_with_options::<Js, _>(format!("(async () => {{{code}\n}})()"), options(false)) {
                    Ok(script) if error.contains("return") => (script, true),
                    _ => { ctx.catch(); return Ok(failed(error)); }
                }
            }
        };
        let result = match app.get::<_, Function>("all").and_then(|all| all.call::<_, Promise>((script, wrapped))) { Ok(result) => result, Err(_) => return Ok(failed(why())) };
        let settle: Function = app.get("settle").map_err(io::Error::other)?;
        let open = || app.get::<_, Function>("open").and_then(|open| open.call::<_, u32>(())).unwrap_or(0);
        loop {
            while ctx.drain_jobs().is_err() { if out_of_time() { return Ok(failed(why())); } }
            match result.state() {
                PromiseState::Rejected => { let _ = result.result::<Js>(); return Ok(failed(why())); }
                PromiseState::Resolved if open() == 0 => {
                    let json = result.result::<String>().and_then(Result::ok).unwrap_or_default();
                    return Ok(Said::Done { value: serde_json::from_str(&json).unwrap_or(Value::Null), printed: printed.take() });
                }
                PromiseState::Pending if open() == 0 => return Ok(failed(if out_of_time() { why() } else { "The script waits for something that never comes. It has no timers. To wait for a command, use write_stdin with yield_ms.".into() })),
                _ => {}
            }
            let Answer { id, result: answer } = hear(&mut input, &mut line)?;
            let (ok, said) = answer.map_or_else(|e| (false, e), |v| (true, v.to_string()));
            if settle.call::<_, ()>((id, ok, said)).is_err() { return Ok(failed(why())); }
        }
    })?;
    say(&end)
}

fn install<'js>(ctx: &Ctx<'js>, names: Vec<String>, call: impl Fn(u32, String, String) + 'js, print: impl Fn(String) + 'js) -> rquickjs::Result<Object<'js>> {
    let make: Function = ctx.eval(APP)?;
    make.call((names, Function::new(ctx.clone(), call)?, Function::new(ctx.clone(), print)?))
}

fn write(output: &mut impl Write, said: &Said) -> io::Result<()> {
    let mut line = serde_json::to_vec(said)?;
    line.push(b'\n');
    output.write_all(&line)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Runs a script to its end. `tool` answers its calls.
    fn runs(code: &str, mut tool: impl FnMut(&str, &Map<String, Value>) -> Result<Value, String>) -> Said {
        let (from_app, mut to_script) = io::pipe().unwrap();
        let (from_script, to_app) = io::pipe().unwrap();
        let start = Start { code: code.into(), names: vec!["read_file".into(), "edit_file".into()] };
        let engine = std::thread::Builder::new().stack_size(4 * STACK).spawn(move || run(io::BufReader::new(from_app), to_app)).unwrap();
        let mut send = |value: Value| to_script.write_all(format!("{value}\n").as_bytes()).unwrap();
        send(json!(start));
        for line in io::BufReader::new(from_script).lines() {
            match serde_json::from_str(&line.unwrap()).unwrap() {
                Said::Call { id, name, args } => send(json!(Answer { id, result: tool(&name, &args) })),
                end => { engine.join().unwrap().unwrap(); return end; }
            }
        }
        panic!("the engine ended without a word")
    }
    fn alone(code: &str) -> Said { runs(code, |name, _| panic!("no call to {name}")) }
    fn done(value: Value) -> Said { Said::Done { value, printed: String::new() } }
    fn error(said: Said) -> String { match said { Said::Failed { error, .. } => error, other => panic!("{other:?}") } }

    #[test]
    fn a_script_uses_results_in_its_next_calls() {
        let mut edited = vec![];
        let said = runs("const changed = [];\nfor (const path of ['a.ts', 'b.ts', 'c.ts']) {\n  const { content } = await read_file({ path });\n  if (/max\\s*=\\s*3/.test(content)) {\n    await edit_file({ path, old_string: 'max = 3', new_string: 'max = 5' });\n    changed.push(path);\n  }\n}\nconsole.log('looked at', 3);\n({ changed, ok: true, none: null, half: 0.5, set: new Set([1]) })",
            |name, args| match name {
                "read_file" => Ok(json!({ "content": if args["path"] == "b.ts" { "min = 1" } else { "max = 3" }, "lines": 1 })),
                _ => { edited.push((args["path"].clone(), args["new_string"].clone())); Ok(json!({})) }
            });
        assert_eq!(edited, [(json!("a.ts"), json!("max = 5")), (json!("c.ts"), json!("max = 5"))]);
        assert_eq!(said, Said::Done { value: json!({ "changed": ["a.ts", "c.ts"], "ok": true, "none": null, "half": 0.5, "set": [1] }), printed: "looked at 3\n".into() });
    }

    /// However the script gives its result back, and whether it waited for its calls or not.
    #[test]
    fn it_ends_with_what_its_last_line_comes_to() {
        let read = |_: &str, args: &Map<String, Value>| Ok(json!(args["path"]));
        for (code, value) in [
            ("(await read_file({ path: 'x' }))", json!("x")), ("read_file({ path: 'x' })", json!("x")), ("({ a: read_file({ path: 'x' }), b: [read_file({ path: 'y' })] })", json!({ "a": "x", "b": ["y"] })),
            ("const a = await read_file({ path: 'x' });\nreturn a;", json!("x")), ("await Promise.all(['a', 'b'].map(path => read_file({ path })))", json!(["a", "b"])),
            ("", Value::Null), ("const a = 1;", Value::Null), ("2n ** 70n", json!("1180591620717411303424")),
        ] { assert_eq!(runs(code, read), done(value), "{code}"); }
        let mut calls = 0;
        assert_eq!(runs("edit_file({ path: 'a' }); 1", |_, _| { calls += 1; Ok(json!({})) }), done(json!(1)));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_refused_call_can_be_caught_and_names_its_line_when_it_is_not() {
        let refuse = |_: &str, _: &Map<String, Value>| Err("The user denied this.".into());
        assert_eq!(runs("let said;\ntry { await read_file({ path: 'a' }) } catch (e) { said = e.message }\nsaid", refuse), done(json!("The user denied this.")));
        let said = error(runs("const x = 1;\nawait read_file({ path: 'a' })", refuse));
        assert!(said.contains("Error: The user denied this.") && said.contains("script.js:2"), "{said}");
        assert!(error(alone("await read_file('a')")).contains("read_file takes one object"));
    }

    #[test]
    fn it_reaches_nothing_but_the_tools_and_comes_to_an_end() {
        for name in ["require", "process", "fetch", "XMLHttpRequest", "WebAssembly", "std", "os", "setTimeout", "Deno", "print"] { assert_eq!(alone(&format!("typeof {name}")), done(json!("undefined")), "{name}"); }
        for code in ["await import('fs')", "await import('os')", "import fs from 'fs'", "const x = (", "nothing_here", "null.x", "throw 'no'"] { assert!(!error(alone(code)).is_empty(), "{code}"); }
        assert!(error(alone("await new Promise(() => {})")).contains("never comes"));
        assert!(error(alone("const f = () => f() + 1; f()")).contains("RangeError") || error(alone("const f = () => f() + 1; f()")).contains("too deep"));
        assert!(!error(alone("const a = []; while (true) a.push('x'.repeat(1e6) + a.length)")).is_empty());
    }
}

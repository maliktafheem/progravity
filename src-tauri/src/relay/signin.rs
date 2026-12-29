//! Sign in to Cloudflare in the user's own browser, in place of making a token and pasting it: OAuth 2.0 with a code
//! and PKCE, and an address on this computer to come back to (RFC 8252). The access that comes back sets the relay up
//! once, is given back right after and is kept nowhere. An update of the relay asks for another sign-in.
//!
//! It needs a client that is registered with Cloudflare. Without one the app offers the token only.
use axum::{extract::{RawQuery, State}, http::{header, HeaderMap, StatusCode}, response::{IntoResponse, Response}, routing::get};
use std::{future::IntoFuture, sync::{Arc, LazyLock, Mutex}, time::Duration};
use tokio::sync::{oneshot, Notify};
use zeroize::Zeroizing;

/// Names the app to Cloudflare. It is public: an app on a user's computer can keep no secret, so PKCE stands in for one.
const CLIENT: &str = "";
/// The two permissions of the token form, in OAuth's names. No `offline_access`: nothing is to be kept.
const SCOPES: &str = "workers-scripts.write account-settings.read";
const LOGIN: &str = "dash.cloudflare.com";
/// How long the user has on Cloudflare's page: a new account takes its time.
const WAIT: Duration = Duration::from_secs(600);
const TOO_LATE: &str = "The sign-in on Cloudflare's page was not finished within 10 minutes. Start it again.";
const CANCELLED: &str = "The Cloudflare sign-in was cancelled.";

static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CANCEL: LazyLock<Notify> = LazyLock::new(Notify::new);

/// A build for development can try a client that is not in the app yet.
fn client() -> &'static str {
    static OWN: LazyLock<Option<String>> = LazyLock::new(|| std::env::var("PROGRAVITY_CLOUDFLARE_CLIENT").ok()
        .filter(|id| cfg!(debug_assertions) && !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')));
    OWN.as_deref().unwrap_or(CLIENT)
}

pub fn available() -> bool { !client().is_empty() }

pub fn cancel() { CANCEL.notify_waiters(); }

type Answer = Result<Zeroizing<String>, &'static str>;

/// One sign-in: what proves that the answer belongs to it.
struct Attempt { state: String, verifier: Zeroizing<String>, port: u16 }

impl Attempt {
    fn new(port: u16) -> Self { Self { state: crate::server::random_token(), verifier: Zeroizing::new(crate::server::random_token()), port } }

    /// By number, not `localhost`: a name can lead elsewhere, and Cloudflare takes any port of this one.
    fn back(&self) -> String { format!("http://127.0.0.1:{}/callback", self.port) }

    fn page(&self, client: &str) -> String {
        let query = url::form_urlencoded::Serializer::new(String::new()).extend_pairs([
            ("response_type", "code"), ("client_id", client), ("redirect_uri", &self.back()), ("scope", SCOPES), ("state", &self.state),
            ("code_challenge", &crate::server::sha256_b64(&self.verifier)), ("code_challenge_method", "S256"),
        ]).finish();
        format!("https://{LOGIN}/oauth2/auth?{query}")
    }

    /// What the browser brings back. None: it does not belong to this sign-in, which goes on waiting.
    fn answer(&self, host: Option<&str>, query: &str) -> Option<Answer> {
        // A page elsewhere that got a name of its own to lead here has that name in `Host`.
        if host != Some(&format!("127.0.0.1:{}", self.port)) || query.len() > 8 * 1024 { return None; }
        let one = |name: &str| {
            let mut found = url::form_urlencoded::parse(query.as_bytes()).filter(|(k, _)| k == name).map(|(_, v)| Zeroizing::new(v.into_owned()));
            found.next().filter(|_| found.next().is_none())
        };
        // As hashes: how long the comparison takes says nothing about the state.
        if crate::server::sha256_b64(&one("state")?) != crate::server::sha256_b64(&self.state) { return None; }
        if one("iss").is_some_and(|iss| iss.trim_end_matches('/') != format!("https://{LOGIN}")) { return None; }
        Some(match (one("error").as_ref().map(|e| e.as_str()), one("code")) {
            (Some("access_denied"), _) => Err("You did not allow it on Cloudflare's page, so nothing was changed."),
            (Some(_), _) => Err("Cloudflare could not finish the sign-in. Try again, or paste a token."),
            (None, Some(code)) if !code.is_empty() && code.bytes().all(|b| b.is_ascii_graphic()) => Ok(code),
            _ => Err("Cloudflare's answer was not complete. Try again, or paste a token."),
        })
    }
}

struct Waiting { attempt: Attempt, done: Mutex<Option<oneshot::Sender<Answer>>> }

/// The page the browser ends on. Its address holds the code, which is worth nothing without the verifier.
fn ends(status: StatusCode, title: &str, text: &str) -> Response {
    let page = format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Progravity</title>\
        <style>body{{font:16px/1.5 system-ui;max-width:32rem;margin:20vh auto;padding:0 1.5rem;color-scheme:light dark}}</style><h1>{title}</h1><p>{text}</p></html>");
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'")], page).into_response()
}

async fn callback(State(waiting): State<Arc<Waiting>>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let query = Zeroizing::new(query.unwrap_or_default());
    let stray = || ends(StatusCode::BAD_REQUEST, "Nothing to do here", "This page does not belong to a sign-in that Progravity waits for.");
    let Some(answer) = waiting.attempt.answer(headers.get(header::HOST).and_then(|h| h.to_str().ok()), &query) else { return stray() };
    let Some(done) = waiting.done.lock().unwrap().take() else { return stray() };
    let page = match &answer {
        Ok(_) => ends(StatusCode::OK, "Signed in", "You can close this page and go back to Progravity."),
        Err(why) => ends(StatusCode::OK, "Not signed in", why),
    };
    let _ = done.send(answer);
    page
}

/// Opens Cloudflare's page and waits until the user allowed it there. `open` shows an address in their browser, `ask`
/// sends a form to Cloudflare's token address.
async fn run(client: &str, wait: Duration, open: impl FnOnce(String) -> Result<(), String>,
             ask: impl FnOnce(Zeroizing<String>) -> Result<(u16, Vec<u8>), String> + Send + 'static) -> Result<Zeroizing<String>, String> {
    // One that still waits, from before the window was loaded again, gives way.
    cancel();
    let _one = ONE.lock().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| format!("Progravity could not wait for the browser's answer: {e}"))?;
    let attempt = Attempt::new(listener.local_addr().map_err(|e| e.to_string())?.port());
    let page = attempt.page(client);
    let (done, answered) = oneshot::channel();
    let waiting = Arc::new(Waiting { attempt, done: Mutex::new(Some(done)) });
    let router = axum::Router::new().route("/callback", get(callback)).with_state(waiting.clone());
    let (close, closed) = oneshot::channel::<()>();
    let server = tokio::spawn(axum::serve(listener, router).with_graceful_shutdown(async { let _ = closed.await; }).into_future());
    let cancelled = CANCEL.notified();
    tokio::pin!(cancelled);
    cancelled.as_mut().enable();
    let code = match open(page) {
        Err(e) => Err(format!("Your browser could not be opened: {e}")),
        Ok(()) => tokio::select! {
            answer = answered => answer.unwrap_or(Err(CANCELLED)).map_err(str::to_owned),
            () = &mut cancelled => Err(CANCELLED.into()),
            () = tokio::time::sleep(wait) => Err(TOO_LATE.into()),
        },
    };
    // The browser still gets its page, and then nobody listens any more.
    let _ = close.send(());
    let abort = server.abort_handle();
    if tokio::time::timeout(Duration::from_secs(2), server).await.is_err() { abort.abort(); }
    let form = Zeroizing::new(url::form_urlencoded::Serializer::new(String::new()).extend_pairs([
        ("grant_type", "authorization_code"), ("code", &*code?), ("redirect_uri", &waiting.attempt.back()), ("client_id", client),
        ("code_verifier", &waiting.attempt.verifier),
    ]).finish());
    let (status, body) = tokio::task::spawn_blocking(move || ask(form)).await.map_err(|e| e.to_string())??;
    let body = Zeroizing::new(body);
    // What Cloudflare says about a refusal can quote what was sent.
    #[derive(serde::Deserialize)]
    struct Access { access_token: Zeroizing<String> }
    serde_json::from_slice::<Access>(&body).ok().map(|a| a.access_token)
        .filter(|t| (200..300).contains(&status) && !t.is_empty() && t.len() <= 8 * 1024 && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| format!("Cloudflare did not finish the sign-in (it answered {status}). Try again, or paste a token."))
}

fn post(path: &str, form: &str) -> Result<(u16, Vec<u8>), String> {
    crate::winhttp::request("POST", LOGIN, path, "Content-Type: application/x-www-form-urlencoded\r\nAccept: application/json\r\n", form.as_bytes())
}

/// The access for one setup of the relay.
pub async fn sign_in(open: impl FnOnce(String) -> Result<(), String>) -> Result<Zeroizing<String>, String> {
    if !available() { return Err("Signing in with Cloudflare is not part of this version. Paste a token.".into()); }
    run(client(), WAIT, open, |form| post("/oauth2/token", &form)).await
}

/// Gives the access back. It would end by itself within the hour, so a failure is only noted.
pub fn give_back(token: &str) {
    let form = Zeroizing::new(url::form_urlencoded::Serializer::new(String::new()).extend_pairs([("token", token), ("client_id", client())]).finish());
    if !matches!(post("/oauth2/revoke", &form), Ok((200..300, _))) { crate::log::add("relay: Cloudflare's access could not be given back and ends by itself".into()); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Fields = HashMap<String, String>;

    fn query(url: &str) -> Fields { url::Url::parse(url).unwrap().query_pairs().into_owned().collect() }
    async fn visit(port: u16, host: &str, path: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        c.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut said = String::new();
        c.read_to_string(&mut said).await.unwrap();
        said
    }

    /// A whole sign-in: `visits` are the pages the browser goes to one after the other, made from the address it was
    /// shown; `answer` is what Cloudflare's token address says. Returns the result, the pages and the form that was sent.
    async fn signs_in(visits: fn(&Fields) -> Vec<(String, String)>, answer: (u16, &str)) -> (Result<String, String>, Vec<String>, Option<Fields>) {
        let (shown, opened) = oneshot::channel::<String>();
        let (sent, form) = std::sync::mpsc::channel();
        let answer = (answer.0, answer.1.as_bytes().to_vec());
        let browser = tokio::spawn(async move {
            let q = query(&opened.await.unwrap());
            let port = url::Url::parse(&q["redirect_uri"]).unwrap().port().unwrap();
            let mut pages = vec![];
            for (host, path) in visits(&q) { pages.push(visit(port, &host.replace("PORT", &port.to_string()), &path).await); }
            pages
        });
        let result = run("client-1", Duration::from_secs(5), move |page| { shown.send(page).unwrap(); Ok(()) }, move |f| { sent.send(f).unwrap(); Ok(answer) }).await;
        let form = form.try_recv().ok().map(|f| url::form_urlencoded::parse(f.as_bytes()).into_owned().collect());
        (result.map(|t| t.to_string()), browser.await.unwrap(), form)
    }

    #[test]
    fn the_page_asks_for_the_two_permissions_and_proves_itself() {
        let attempt = Attempt::new(4711);
        let page = attempt.page("client-1");
        assert!(page.starts_with("https://dash.cloudflare.com/oauth2/auth?"));
        let q = query(&page);
        let want = [("response_type", "code"), ("client_id", "client-1"), ("redirect_uri", "http://127.0.0.1:4711/callback"),
            ("scope", "workers-scripts.write account-settings.read"), ("code_challenge_method", "S256"), ("state", &attempt.state)];
        for (key, value) in want { assert_eq!(q[key], value); }
        assert_eq!(q["code_challenge"], crate::server::sha256_b64(&attempt.verifier));
        assert!(q.len() == 7 && attempt.verifier.len() == 43 && !page.contains(&*attempt.verifier), "the verifier stays here");
        assert_ne!(Attempt::new(1).state, Attempt::new(1).state);
    }

    #[test]
    fn only_an_answer_to_this_sign_in_counts() {
        let a = Attempt::new(4711);
        let host = Some("127.0.0.1:4711");
        let good = format!("code=abc&state={}", a.state);
        assert_eq!(a.answer(host, &good).unwrap().unwrap().as_str(), "abc");
        assert!(a.answer(host, &format!("{good}&iss=https%3A%2F%2Fdash.cloudflare.com%2F")).unwrap().is_ok());
        for (host, query) in [
            (Some("evil.example:4711"), good.clone()), (None, good.clone()), (Some("127.0.0.1:1"), good.clone()),
            (host, "code=abc".into()), (host, "code=abc&state=".into()), (host, format!("code=abc&state={}x", a.state)),
            (host, format!("{good}&state={}", a.state)), (host, format!("{good}&iss=https%3A%2F%2Fevil.example")),
            (host, format!("{good}&x={}", "y".repeat(9000))),
        ] { assert!(a.answer(host, &query).is_none(), "{query}"); }
        for query in ["error=access_denied", "error=server_error&error_description=secret", "code=", "code=a%20b", "code=a&code=b", ""] {
            let said = a.answer(host, &format!("{query}&state={}", a.state)).unwrap().unwrap_err();
            assert!(!said.contains("secret"), "{query}: {said}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_browsers_answer_becomes_access_and_strangers_change_nothing() {
        let (result, pages, form) = signs_in(|q| {
            let ok = format!("/callback?code=the-code&state={}", q["state"]);
            vec![("127.0.0.1:PORT".into(), "/".into()), ("127.0.0.1:PORT".into(), "/callback?code=evil&state=guess".into()), ("evil.example".into(), ok.clone()), ("127.0.0.1:PORT".into(), ok)]
        }, (200, r#"{"access_token":"tok-1","token_type":"bearer","expires_in":3600}"#)).await;
        assert_eq!(result.unwrap(), "tok-1");
        assert_eq!(pages.iter().map(|p| &p[9..12]).collect::<Vec<_>>(), ["404", "400", "400", "200"]);
        assert!(pages[3].contains("go back to Progravity") && pages[3].contains("no-store") && !pages[3].contains("the-code"), "{}", pages[3]);
        let form = form.unwrap();
        assert_eq!((form["grant_type"].as_str(), form["code"].as_str(), form["client_id"].as_str()), ("authorization_code", "the-code", "client-1"));
        assert!(form["code_verifier"].len() == 43 && form["redirect_uri"].starts_with("http://127.0.0.1:"));

        let (result, pages, form) = signs_in(|q| vec![("127.0.0.1:PORT".into(), format!("/callback?error=access_denied&state={}", q["state"]))], (200, "{}")).await;
        assert!(result.unwrap_err().contains("You did not allow it") && pages[0].contains("Not signed in") && form.is_none());
        for answer in [(400, r#"{"error":"invalid_grant","error_description":"the-code"}"#), (200, "{}"), (200, r#"{"access_token":"a b"}"#), (500, r#"{"access_token":"tok"}"#)] {
            let (result, ..) = signs_in(|q| vec![("127.0.0.1:PORT".into(), format!("/callback?code=the-code&state={}", q["state"]))], answer).await;
            let said = result.unwrap_err();
            assert!(said.contains("did not finish the sign-in") && !said.contains("the-code"), "{said}");
        }

        // Cancel, a second one, too late, no browser: nothing goes to Cloudflare, and the next one can start.
        let never = |_: Zeroizing<String>| -> Result<(u16, Vec<u8>), String> { panic!("nothing to ask for") };
        let stop = tokio::spawn(async { tokio::time::sleep(Duration::from_millis(200)).await; cancel(); });
        assert_eq!(run("c", Duration::from_secs(5), |_| Ok(()), never).await.unwrap_err(), CANCELLED);
        stop.await.unwrap();
        let first = tokio::spawn(run("c", Duration::from_secs(5), |_| Ok(()), never));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(run("c", Duration::from_millis(50), |_| Ok(()), never).await.unwrap_err(), TOO_LATE);
        assert_eq!(first.await.unwrap().unwrap_err(), CANCELLED);
        assert!(run("c", Duration::from_secs(5), |_| Err("none".into()), never).await.unwrap_err().contains("could not be opened"));
    }
}

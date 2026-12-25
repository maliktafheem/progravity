//! The file view of what a task leaves behind: pictures, PDF pages, tables and formatted text, and the
//! two ways out of the app, the file's own program and its folder. Read only, inside the project folder,
//! through the same path checks as every other read.
use super::{office, workspace_root, Preview};
use crate::{attach, browse, tools, vision::preview};
use serde::Serialize;
use serde_json::Value;
use std::{fs::File, io::Read, path::{Path, PathBuf}};
use tauri::{ipc::Response, AppHandle, Webview};
use tauri_plugin_opener::OpenerExt;

/// The largest file shown. A larger one opens in its own program.
const MAX: u64 = 64 * 1024 * 1024;
const PAGES: u32 = 200;
const PAGE_WIDTH: u32 = 1400;
const PICTURES: [&str; 9] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg", "ico"];
/// What opens in its own program: documents, pictures and media. Nothing that runs (a program, a
/// script, a shortcut, an Office file with macros — including legacy OLE .doc/.xls/.ppt/.rtf): for those there is the folder.
const OPENS: [&str; 37] = ["pdf", "docx", "odt", "xlsx", "ods", "csv", "tsv", "pptx", "odp", "epub",
    "png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg", "ico", "tif", "tiff", "heic", "mp4", "webm", "mov", "mkv",
    "mp3", "wav", "m4a", "ogg", "flac", "html", "htm", "md", "txt", "log", "json"];

/// What the view shows. `Text` files have their text in `Preview::text`.
#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind { #[default] Text, Rich, Table, Image, Pdf, Other }

#[derive(Serialize, Default, Debug)]
pub(crate) struct Shown {
    pub kind: Kind,
    /// It can open in its own program (`files_open`).
    pub opens: bool,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub blocks: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<office::Sheet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    /// Why there is nothing to see, or what is left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// A PDF that Windows reads by its path: it has passed the same checks as a file read here.
fn pdf(file: &Path) -> Result<PathBuf, String> {
    let size = tools::open_verified(file, File::options().read(true)).and_then(|f| f.metadata()).map_err(|e| e.to_string())?.len();
    if size > MAX { return Err("The file is too large to show here.".into()); }
    Ok(display(file))
}

fn bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = tools::open_verified(path, File::options().read(true)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    file.take(MAX + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 > MAX { return Err("The file is too large to show here.".into()); }
    Ok(out)
}

pub(super) fn read(root: &Path, path: &str) -> Result<Preview, String> {
    let file = tools::resolve_at(root, Path::new(path), false)?;
    let kind = extension(&file);
    let opens = OPENS.contains(&kind.as_str());
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let shown = |shown: Shown| Ok(Preview { size, shown: Shown { opens, ..shown }, ..Default::default() });
    let other = |note: String| shown(Shown { kind: Kind::Other, note: Some(note), ..Default::default() });
    match kind.as_str() {
        kind if PICTURES.contains(&kind) => if size > MAX { other("The file is too large to show here.".into()) } else { shown(Shown { kind: Kind::Image, ..Default::default() }) },
        "pdf" => match pdf(&file).and_then(|file| preview::pdf_pages(&file)) {
            Ok(pages) => shown(Shown { kind: Kind::Pdf, pages: Some(pages.min(PAGES)), note: (pages > PAGES).then(|| format!("Only the first {PAGES} of {pages} pages are shown.")), ..Default::default() }),
            Err(e) => other(e),
        },
        "xlsx" | "xlsm" => match bytes(&file).and_then(office::excel) {
            Ok(sheets) => shown(Shown { kind: Kind::Table, sheets, ..Default::default() }),
            Err(e) => other(e),
        },
        "docx" | "docm" => match bytes(&file).and_then(office::word) {
            Ok((blocks, more)) => shown(Shown { kind: Kind::Rich, blocks, note: more.then(|| "Only the start of the document is shown.".into()), ..Default::default() }),
            Err(e) => other(e),
        },
        _ => match super::read(root, path) {
            Ok(mut text) => {
                text.shown.opens = opens;
                match kind.as_str() {
                    "md" | "markdown" => { text.shown.kind = Kind::Rich; text.shown.blocks = crate::gemini::blocks::markdown_to_blocks(&text.text); }
                    "csv" | "tsv" => {
                        let mut sheet = office::separated(&text.text, kind == "tsv");
                        sheet.more |= text.truncated;
                        if !sheet.rows.is_empty() { text.shown.kind = Kind::Table; text.shown.sheets = vec![sheet]; }
                    }
                    _ => {}
                }
                Ok(text)
            }
            // A file without text has a name, a size, a folder and maybe a program.
            Err(e) if e == tools::BINARY || opens => other(if opens { "Progravity does not show this kind of file.".into() } else { e }),
            Err(e) => Err(e),
        },
    }
}

/// The path as other programs take it, without Windows' `\\?\` in front.
fn display(path: &Path) -> PathBuf { browse::display_path(path).into() }

fn find(project: &str, chat: Option<&str>, path: &str) -> Result<PathBuf, String> {
    tools::resolve_at(&workspace_root(project, chat)?, Path::new(path), false)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|_| "The file preview failed.")?
}

/// A picture's bytes.
#[tauri::command]
pub(crate) async fn files_image(webview: Webview, project: String, chat: Option<String>, path: String) -> Result<Response, String> {
    attach::main_only(&webview)?;
    blocking(move || {
        let file = find(&project, chat.as_deref(), &path)?;
        if !PICTURES.contains(&extension(&file).as_str()) { return Err("This is not a picture.".into()); }
        bytes(&file).map(Response::new)
    }).await
}

/// One page of a PDF (counted from 0) as a JPEG.
#[tauri::command]
pub(crate) async fn files_page(webview: Webview, project: String, chat: Option<String>, path: String, page: u32) -> Result<Response, String> {
    attach::main_only(&webview)?;
    blocking(move || {
        let file = find(&project, chat.as_deref(), &path)?;
        if extension(&file) != "pdf" || page >= PAGES { return Err("This page cannot be shown.".into()); }
        preview::pdf_page(&pdf(&file)?, PAGE_WIDTH, page).map(Response::new)
    }).await
}

/// Open a file in its own program, or show it in its folder.
#[tauri::command]
pub(crate) async fn files_open(app: AppHandle, webview: Webview, project: String, chat: Option<String>, path: String, folder: bool) -> Result<(), String> {
    attach::main_only(&webview)?;
    let file = blocking(move || find(&project, chat.as_deref(), &path)).await?;
    if folder { return app.opener().reveal_item_in_dir(display(&file)).map_err(|e| e.to_string()); }
    if !OPENS.contains(&extension(&file).as_str()) {
        return Err("Progravity does not start this kind of file. Show it in its folder instead.".into());
    }
    app.opener().open_path(browse::display_path(&file), None::<&str>).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_file_shows_as_what_it_is() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path();
        std::fs::write(root.join("q4.XLSX"), office::tests::book(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#)).unwrap();
        for (name, text) in [("notes.md", "# Plan\n\ntext"), ("data.csv", "a,b\n1,2"), ("empty.csv", ""), ("main.rs", "fn main() {}"),
            ("chart.png", "png"), ("bad.xlsx", "not a zip"), ("page.html", "<p>")] { std::fs::write(root.join(name), text).unwrap(); }
        for name in ["deck.pptx", "tool.exe"] { std::fs::write(root.join(name), b"a\0b").unwrap(); }
        let see = |name: &str| read(root, name).unwrap();
        let kind = |name: &str| { let p = see(name); (p.shown.kind, p.shown.opens) };
        assert_eq!(kind("q4.XLSX"), (Kind::Table, true));
        assert_eq!(kind("notes.md"), (Kind::Rich, true));
        assert_eq!((see("notes.md").text.as_str(), &see("notes.md").shown.blocks[0]["t"]), ("# Plan\n\ntext", &"h".into()), "the source stays at hand");
        assert_eq!((kind("data.csv"), see("data.csv").shown.sheets[0].rows.len()), ((Kind::Table, true), 2));
        assert_eq!(kind("empty.csv"), (Kind::Text, true));
        assert_eq!((kind("main.rs"), see("main.rs").text.as_str()), ((Kind::Text, false), "fn main() {}"));
        assert_eq!((kind("chart.png"), see("chart.png").size), ((Kind::Image, true), 3));
        assert_eq!((kind("bad.xlsx"), see("bad.xlsx").shown.note), ((Kind::Other, true), Some("The file is damaged or not finished.".into())));
        assert_eq!(kind("page.html"), (Kind::Text, true));
        assert_eq!(kind("deck.pptx"), (Kind::Other, true));
        assert_eq!(kind("tool.exe"), (Kind::Other, false), "a program shows, and never starts");
        assert!(read(root, "../q4.xlsx").is_err() && read(root, "gone.md").is_err());
        let sent = serde_json::to_value(see("main.rs")).unwrap();
        assert_eq!((sent["kind"].as_str(), sent.get("sheets"), sent.get("note")), (Some("text"), None, None));
    }

    #[test]
    fn nothing_that_runs_opens() {
        for kind in ["exe", "bat", "cmd", "ps1", "js", "vbs", "lnk", "msi", "scr", "hta", "xlsm", "docm", "pptm", "doc", "xls", "ppt", "rtf", "py", "url", "iso", "zip", ""] {
            assert!(!OPENS.contains(&kind), "{kind}");
        }
    }
}

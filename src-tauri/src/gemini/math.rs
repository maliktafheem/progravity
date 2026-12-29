//! Gemini's LaTeX (`$x$`, `$$x$$`) as MathML data for the UI. math-core writes MathML Core, which
//! WebView2 draws natively in Cambria Math; it is read back here into plain data
//! (`[tag, {attrs}, ...children]`), so the UI rebuilds it from an allowlist (Thread.tsx `MathView`)
//! and never inserts markup.
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{mpsc, LazyLock, Mutex, OnceLock},
};

/// Longer formulas stay as their LaTeX source: nobody reads a 16 KB equation, and it bounds the work.
const MAX_TEX: usize = 16 * 1024;
const MAX_DEPTH: usize = 40;
const STACK: usize = 4 << 20;
const CACHE_CAP: usize = 256;

type MathCacheMap = HashMap<(String, bool), Option<Value>>;

static MATH_CACHE: LazyLock<Mutex<MathCacheMap>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

type MathJob = (String, bool, mpsc::SyncSender<Option<Value>>);

fn deep_worker() -> Option<&'static Mutex<mpsc::Sender<MathJob>>> {
    static WORKER: OnceLock<Option<Mutex<mpsc::Sender<MathJob>>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<MathJob>();
            std::thread::Builder::new()
                .name("pg-math".into())
                .stack_size(STACK)
                .spawn(move || {
                    while let Ok((latex, block, reply)) = rx.recv() {
                        let display = if block { MathDisplay::Block } else { MathDisplay::Inline };
                        let out = converter()
                            .and_then(|c| c.convert_with_local_state(&latex, display).ok())
                            .and_then(|res| tree(&res.mathml));
                        let _ = reply.send(out);
                    }
                })
                .ok()?;
            Some(Mutex::new(tx))
        })
        .as_ref()
}

fn converter() -> Option<&'static LatexToMathML> {
    static CONVERTER: OnceLock<Option<LatexToMathML>> = OnceLock::new();
    CONVERTER.get_or_init(|| LatexToMathML::new(MathCoreConfig::default(), vec![]).ok()).as_ref()
}

/// `latex` as a MathML node, or None when math-core cannot read it (the caller then shows the
/// source as code, as before).
pub fn tex(latex: &str, block: bool) -> Option<Value> {
    let latex = latex.trim();
    if latex.is_empty() || latex.len() > MAX_TEX {
        return None;
    }
    let key = (latex.to_owned(), block);
    if let Some(cached) = MATH_CACHE.lock().unwrap().get(&key).cloned() {
        return cached;
    }
    // math-core descends recursively before the tokenizer sees its output. Bound group
    // nesting ({…}, \left…\right, \begin…\end, \sqrt[…]), style switches that nest until the
    // end of a group (\displaystyle, \rm, \bf, …), and unbraced command/script chains
    // (\sqrt\sqrt x, \frac1\frac1 x, x^y_z^w…); a long aligned block with balanced groups is fine.
    let (mut depth, mut chain, mut roots) = (0usize, 0usize, 0usize);
    let (mut style_stack, mut style_here, mut unbraced_two_arg, mut script_chain) = (Vec::<usize>::new(), 0usize, 0usize, 0usize);
    let mut chars = latex.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                depth += 1;
                style_stack.push(style_here);
                style_here = 0;
                script_chain = 0;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                style_here = style_stack.pop().unwrap_or(0);
                script_chain = 0;
            }
            // Only a root's own index: an interval such as [0, 1) never closes its bracket.
            ']' if roots > 0 => { roots -= 1; depth = depth.saturating_sub(1); }
            '^' | '_' => {
                script_chain += 1;
                if script_chain > 24 { return None; }
            }
            '\\' => {
                // The command's name: letters, or one other character (\\, \{, \,).
                let mut name = String::new();
                while let Some(c) = chars.next_if(char::is_ascii_alphabetic) { name.push(c); }
                if name.is_empty() { chars.next(); }
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                match name.as_str() {
                    "left" | "begin" => {
                        depth += 1;
                        style_stack.push(style_here);
                        style_here = 0;
                        unbraced_two_arg = 0;
                        script_chain = 0;
                    }
                    "right" | "end" => {
                        depth = depth.saturating_sub(1);
                        style_here = style_stack.pop().unwrap_or(0);
                        unbraced_two_arg = 0;
                        script_chain = 0;
                    }
                    "sqrt" if chars.next_if_eq(&'[').is_some() => { depth += 1; roots += 1; }
                    "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle"
                    | "rm" | "bf" | "it" | "tt" | "sf" | "sc" | "cal" | "frak" | "Bbb" | "oldstyle" | "sl" => {
                        style_here += 1;
                    }
                    "frac" | "dfrac" | "tfrac" | "cfrac" | "binom" | "dbinom" | "tbinom"
                    | "overset" | "underset" | "stackrel" => {
                        if chars.peek() != Some(&'{') {
                            unbraced_two_arg += 1;
                        } else {
                            unbraced_two_arg = 0;
                        }
                    }
                    _ => {
                        if name.is_empty() {
                            unbraced_two_arg = 0;
                            script_chain = 0;
                        }
                    }
                }
                chain = if chars.peek() == Some(&'\\') { chain + 1 } else { 0 };
            }
            '&' | ',' | '+' | '=' | ';' => {
                unbraced_two_arg = 0;
                script_chain = 0;
            }
            _ => {}
        }
        let total_styles: usize = style_here + style_stack.iter().sum::<usize>();
        if depth > 24 || chain > 24 || total_styles > 24 || unbraced_two_arg > 24 { return None; }
    }
    let display = if block { MathDisplay::Block } else { MathDisplay::Inline };
    let result = if latex.len() < 256 {
        converter()
            .and_then(|c| c.convert_with_local_state(latex, display).ok())
            .and_then(|res| tree(&res.mathml))
    } else {
        // Reuse a single 4 MiB-stack worker thread instead of spawning an OS thread per formula.
        let worker = deep_worker()?;
        let (rtx, rrx) = mpsc::sync_channel(1);
        let sent = worker.lock().unwrap().send((latex.to_owned(), block, rtx)).is_ok();
        if !sent { return None; }
        rrx.recv().ok()?
    };
    let mut cache = MATH_CACHE.lock().unwrap();
    if cache.len() >= CACHE_CAP {
        cache.clear();
    }
    cache.insert(key, result.clone());
    result
}

/// The `<math>` element of math-core's output as nested arrays.
fn tree(mathml: &str) -> Option<Value> {
    let tok = Tokenizer::new(Sink(RefCell::new(vec![json!(["", {}])])), Default::default());
    let input = BufferQueue::default();
    input.push_back(mathml.into());
    let _ = tok.feed(&input);
    tok.end();
    let mut stack = tok.sink.0.take();
    while stack.len() > 1 {
        let node = stack.pop()?;
        append(&mut stack, node);
    }
    stack.pop()?.as_array()?.iter().skip(2).find(|n| n[0] == "math").cloned()
}

struct Sink(RefCell<Vec<Value>>);

impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut stack = self.0.borrow_mut();
        if stack.is_empty() { return TokenSinkResult::Continue; }
        match token {
            Token::TagToken(tag) => match tag.kind {
                TagKind::StartTag => {
                    let attrs: Map<String, Value> =
                        tag.attrs.iter().map(|a| (a.name.local.to_string(), json!(a.value.to_string()))).collect();
                    let node = json!([tag.name.to_string(), attrs]);
                    if stack.len() >= MAX_DEPTH {
                        stack.clear();
                        return TokenSinkResult::Continue;
                    }
                    if tag.self_closing {
                        append(&mut stack, node);
                    } else {
                        stack.push(node);
                    }
                }
                TagKind::EndTag => {
                    if stack.len() > 1 {
                        if let Some(node) = stack.pop() {
                            append(&mut stack, node);
                        }
                    }
                }
            },
            Token::CharacterTokens(text) => {
                let Some(Value::Array(parent)) = stack.last_mut() else { return TokenSinkResult::Continue };
                // Layout whitespace between elements is not content; text in mtext and ms is.
                let keeps_space = matches!(parent[0].as_str(), Some("mtext" | "ms"));
                if text.trim().is_empty() && !keeps_space {
                    return TokenSinkResult::Continue;
                }
                let has_kids = parent.len() > 2;
                match parent.last_mut() {
                    Some(Value::String(s)) if has_kids => s.push_str(&text),
                    _ => parent.push(json!(text.to_string())),
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn append(stack: &mut [Value], node: Value) {
    if let Some(Value::Array(parent)) = stack.last_mut() {
        parent.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, ops::Add};

    fn walk(node: &Value, tags: &mut BTreeSet<String>, attrs: &mut BTreeSet<String>) {
        let Some(arr) = node.as_array() else { return };
        tags.insert(arr[0].as_str().unwrap().to_owned());
        attrs.extend(arr[1].as_object().unwrap().keys().cloned());
        for kid in &arr[2..] {
            walk(kid, tags, attrs);
        }
    }

    #[test]
    fn latex_becomes_mathml_data() {
        assert_eq!(tex("x", false), Some(json!(["math", {}, ["mi", {}, "x"]])));
        let block = tex(r"\frac{2}{0.27}", true).unwrap();
        assert_eq!(block[1]["display"], "block");
        assert_eq!(block[2][0], "mfrac");
        assert_eq!(tex(r"\frac{1}{", false), None, "unreadable LaTeX is left to the caller");
        assert_eq!(tex("  ", false), None);
        assert_eq!(tex(&"x".repeat(MAX_TEX + 1), false), None);
        assert!(tex(&format!("{}x{}", "{".repeat(500), "}".repeat(500)), false).is_none());
        assert!(tex(&format!("{}x", r"\sqrt".repeat(500)), false).is_none());
        for (open, close) in [(r"\left(", r"\right)"), (r"\begin{matrix}", r"\end{matrix}"), (r"\sqrt[", "]{x}")] {
            let nested = |n: usize| format!("{}x{}", open.repeat(n), close.repeat(n));
            assert!(tex(&nested(3), false).is_some(), "{open}");
            assert!(tex(&nested(600), false).is_none(), "{open}");
        }
        assert!(tex(&r"[0, 1) \cup ".repeat(40).add("x"), true).is_some(), "brackets that never close nest nothing");
        assert!(tex(&r"\left( a \right) \begin{matrix} b \end{matrix} \sqrt[3]{c} ".repeat(40), true).is_some(), "side by side is no depth");
        // Nesting the guard does not see must not end the app either.
        for form in [r"\frac1", r"\displaystyle x ", r"\binom1", r"\rm x", r"\rm1", r"\bf1", "x^y_"] {
            let _ = tex(&format!("{}x", form.repeat(MAX_TEX / form.len() - 1)), false);
        }
        // An aligned block has many commands, none of them taking the next as its argument.
        let aligned = format!(r"\begin{{aligned}} {} \end{{aligned}}", r"a_i &= \frac{\alpha}{\beta} \cdot \sqrt{\gamma} \\ ".repeat(12));
        assert!(aligned.matches('\\').count() > 90, "far more than the old limit of 48");
        assert!(tex(&aligned, true).is_some(), "a long aligned block still becomes maths");
        let lt = tex("a < b", false).unwrap();
        assert!(lt.to_string().contains("\"<\""), "entities are decoded: {lt}");
    }

    /// Every element and attribute math-core writes for the LaTeX Gemini uses (a long technical review,
    /// physics, statistics, matrices) is one the UI's allowlist (Thread.tsx `MATH_TAGS`,
    /// `MATH_ATTRS`) keeps; a new one fails here before it silently disappears on screen.
    #[test]
    fn output_stays_inside_the_ui_allowlist() {
        let corpus = [
            r"\lambda_{\max}(P) = \frac{\|H\|_2^2}{\sigma^2} + \lambda",
            r"z_k = z_{k-1} - \mu(Pz_{k-1}-q)",
            r"D \in \mathbb{R}^{n \times m}, n < m",
            r"\mu < \frac{2}{\lambda_{\max}(P)} \implies \mu_{\max} = \mathbf{7.407}",
            r"Q = 200\text{-}300",
            r"\min_x \frac{1}{2\sigma^2}\|Hx - y\|_2^2 + \lambda_1 r_{\text{Flow}}(x)",
            r"D_\sigma(x) = x - \nabla g_\sigma(x)",
            r"\sum_{i=1}^{n} x_i^2 \leq \int_0^\infty e^{-t^2}\,dt = \frac{\sqrt{\pi}}{2}",
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix} \begin{bmatrix} 1 \\ 0 \end{bmatrix}",
            r"\begin{aligned} f(x) &= x^2 \\ f'(x) &= 2x \end{aligned}",
            r"\begin{cases} 1 & x > 0 \\ 0 & \text{otherwise} \end{cases}",
            r"\hat{x}, \tilde{y}, \bar{z}, \vec{v}, \dot{a}, \overline{AB}, \underbrace{a+b}_{n}",
            r"\sqrt[3]{x}, \binom{n}{k}, \lim_{n \to \infty} \left( 1 + \frac{1}{n} \right)^n",
            r"\mathcal{L}, \mathrm{d}x, \operatorname{argmin}_\theta, \partial_t u = \Delta u",
            r"\{20, 40, 80\}, \ell_2, \ell_0, \epsilon^2, \infty, -\infty, \pm, \cdot, \approx",
            r"\boxed{E = mc^2}, \cancel{x}, \color{red}{x}",
        ];
        let (mut tags, mut attrs) = (BTreeSet::new(), BTreeSet::new());
        for latex in corpus {
            for block in [false, true] {
                if let Some(node) = tex(latex, block) {
                    walk(&node, &mut tags, &mut attrs);
                } else {
                    assert!(latex.contains("cancel") || latex.contains("color"), "math-core read none of: {latex}");
                }
            }
        }
        let allowed_tags: BTreeSet<&str> = [
            "math", "mrow", "mi", "mn", "mo", "ms", "mtext", "mspace", "msub", "msup", "msubsup", "mfrac", "msqrt",
            "mroot", "mover", "munder", "munderover", "mtable", "mtr", "mtd", "mstyle", "mpadded", "mphantom", "menclose",
        ]
        .into();
        let allowed_attrs: BTreeSet<&str> = [
            "mathvariant", "displaystyle", "stretchy", "fence", "separator", "lspace", "rspace", "width", "height", "depth",
            "accent", "accentunder", "columnalign", "rowalign", "columnspacing", "rowspacing", "linethickness", "scriptlevel",
            "form", "largeop", "movablelimits", "symmetric", "minsize", "maxsize", "notation", "display",
            // `style` aligns the columns of aligned and cases (and colours \color); the UI keeps only
            // a few properties of it. `class` (math-core's \cancel polyfill) is dropped by the UI.
            "style", "class",
        ]
        .into();
        let extra_tags: Vec<_> = tags.iter().filter(|t| !allowed_tags.contains(t.as_str())).collect();
        let extra_attrs: Vec<_> = attrs.iter().filter(|a| !allowed_attrs.contains(a.as_str())).collect();
        assert!(extra_tags.is_empty() && extra_attrs.is_empty(), "outside the allowlist: tags {extra_tags:?}, attributes {extra_attrs:?}");
    }
}

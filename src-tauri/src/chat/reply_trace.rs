use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Trace {
    pub recovered_steps: usize,
    pub recovered_answer: bool,
    /// Which of Gemini's replies to this message is the last. After each card it goes on as a new one, which says
    /// only what comes next.
    index: u64,
    /// What the ones before it said.
    earlier: Vec<(u64, Value)>,
    anchors: Vec<Option<Anchor>>,
    /// The hollow engine's reply as it stands while it streams: a tool call recorded without an
    /// anchor of its own is anchored here, so the lines Gemini writes between steps fold into the
    /// work trace and the answer stands alone (live 2026-12-14: no anchor ever reached the trace
    /// after the move to the hollow engine, so every reply kept its step-by-step lines).
    live: Option<Value>,
}

pub(super) struct Anchor {
    reply_index: u64,
    blocks: Vec<String>,
    paragraph: bool,
}

impl Anchor {
    /// The reply's blocks as they stand now.
    fn of(blocks: &Value, reply_index: u64) -> Option<Self> {
        // Gemini's suggestions always stand last, so text that comes later goes before them.
        let blocks: Vec<_> = blocks.as_array()?.iter().filter(|b| b["t"] != "next").collect();
        Some(Self {
            reply_index,
            paragraph: blocks.last().is_some_and(|block| block["t"] == "p"),
            blocks: blocks.iter().map(|b| plain(b)).collect(),
        })
    }

    #[cfg(test)]
    pub fn read(view: &Value) -> Option<Self> {
        let blocks = view["blocks"].as_array()?;
        Some(Self {
            reply_index: view["replyIndex"].as_u64()?,
            paragraph: blocks.last().is_some_and(|block| block["t"] == "p"),
            blocks: blocks.iter().map(plain).collect(),
        })
    }

    fn reanchor(&self, final_text: &[String], blocks: &[&Value]) -> Option<Point> {
        // Earlier blocks must still match in full. Only the last paragraph can grow past the cut.
        let Some((last, earlier)) = self.blocks.split_last() else {
            return Some(Point(0, 0));
        };
        let i = earlier.len();
        if final_text.get(..i)? != earlier {
            return None;
        }
        let text = final_text.get(i)?;
        if text == last {
            return Some(Point(i + 1, 0));
        }
        (self.paragraph && blocks[i]["t"] == "p" && text.starts_with(last))
            .then_some(Point(i, last.len()))
    }
}

/// How much of `after` ends the sentence that `before` broke off in. Google can send the last words of a line only
/// after the call that the line is about (live 2026-12-31: "Checking the installed Node.js version", call, " first.").
fn rest_of_sentence(before: &str, after: &str) -> usize {
    let ends = |c: char| matches!(c, '.' | '!' | '?' | ':' | '…');
    if before.trim_end().is_empty() || before.trim_end().ends_with(ends) || after.starts_with(char::is_uppercase) { return 0; }
    after.char_indices().find(|&(i, c)| ends(c) && after[i + c.len_utf8()..].chars().next().is_none_or(|next| next.is_whitespace() || next.is_uppercase()))
        .map_or(after.len(), |(i, c)| i + c.len_utf8())
}

impl Trace {
    pub fn next_prompt(&mut self) {
        self.index = 0;
        self.earlier.clear();
        self.anchors.iter_mut().for_each(|anchor| *anchor = None);
        self.live = None;
    }

    /// Gemini goes on after a card: what it said so far stays before what it says next, and a step that comes before
    /// its next word stands after all of it.
    pub fn next_reply(&mut self) {
        let Some(said) = self.live.replace(json!([])) else { return };
        self.earlier.push((self.index, said));
        self.index += 1;
    }

    /// The blocks so far of the reply that streams now.
    pub fn set_live(&mut self, blocks: &Value) { self.live = Some(blocks.clone()); }

    /// `blocks`, the last reply's, after what the ones before it said.
    pub fn whole(&self, blocks: &Value) -> Value {
        json!(self.earlier.iter().map(|(_, b)| b).chain([blocks]).flat_map(|b| b.as_array().into_iter().flatten()).collect::<Vec<_>>())
    }

    pub fn record(&mut self, event: &mut Value, anchor: Option<Anchor>) {
        let anchor = anchor.or_else(|| self.live.as_ref().and_then(|blocks| Anchor::of(blocks, self.index)));
        if let Some(anchor) = &anchor {
            let (block, chars) = match anchor.blocks.last().filter(|_| anchor.paragraph) {
                Some(last) => (anchor.blocks.len() - 1, last.chars().count()),
                None => (anchor.blocks.len(), 0),
            };
            event["at"] =
                json!({ "block": block, "chars": chars, "replyIndex": anchor.reply_index });
        }
        self.anchors.push(anchor);
    }

    pub fn finish(
        self,
        blocks: &mut Value,
        tools: &mut [Value],
        same_tools: bool,
    ) -> Option<Value> {
        for tool in tools.iter_mut().filter_map(Value::as_object_mut) {
            tool.remove("at");
        }
        let split = if same_tools { self.split(blocks, tools.len(), Some(tools)) } else { None };
        *blocks = self.whole(blocks);
        split
    }

    /// The streaming reply split at its steps so far: sent with a step as it is recorded, so the
    /// line before it folds at once instead of when Gemini next writes.
    pub fn live_split(&self) -> Option<Value> {
        self.live.as_ref().and_then(|blocks| self.split(blocks, self.anchors.len(), None))
    }

    /// The reply's blocks and their split so far, for saving them before the reply ends.
    pub fn live_text(&self) -> Option<(Value, Option<Value>)> {
        let blocks = self.whole(self.live.as_ref()?);
        blocks.as_array().is_some_and(|b| !b.is_empty()).then(|| (blocks, self.live_split()))
    }

    /// Split into the text between steps and the answer so far.
    fn split(
        &self,
        blocks: &Value,
        tool_count: usize,
        mut saved_tools: Option<&mut [Value]>,
    ) -> Option<Value> {
        if self.anchors.iter().all(Option::is_none) {
            return None;
        }
        let mut joined = vec![];
        let mut spans = vec![];
        for (index, reply) in self
            .earlier
            .iter()
            .map(|(i, b)| (*i, b))
            .chain(std::iter::once((self.index, blocks)))
        {
            let start = joined.len();
            joined.extend(reply.as_array().into_iter().flatten());
            spans.push((index, start, joined.len()));
        }
        let final_text: Vec<_> = joined.iter().map(|block| plain(block)).collect();
        let mut work = vec![];
        let mut start = Point(0, 0);
        let mut matched = false;
        for i in 0..tool_count {
            let anchor = self.anchors.get(i).and_then(Option::as_ref);
            let end = anchor
                .and_then(|a| {
                    let (_, from, to) =
                        *spans.iter().find(|(index, _, _)| *index == a.reply_index)?;
                    let Point(block, byte) =
                        a.reanchor(&final_text[from..to], &joined[from..to])?;
                    Some(Point(from + block, byte))
                })
                .filter(|end| *end >= start);
            // A growing paragraph can turn a formerly safe boundary into part of a formula.
            if let Some(mut end) = end.filter(|end| !end.splits_math(&joined)) {
                if let Some((before, after)) = final_text.get(end.0).map(|text| text.split_at(end.1)) {
                    let whole = Point(end.0, end.1 + rest_of_sentence(before, after));
                    if !whole.splits_math(&joined) { end = whole; }
                }
                if let Some(tools) = &mut saved_tools {
                    tools[i]["at"] = json!({ "block": end.0, "chars": final_text.get(end.0)
                        .map_or(0, |text| text[..end.1].chars().count()) });
                }
                if end > start {
                    work.push(json!({ "blocks": slice(&joined, start, end) }));
                }
                start = end;
                matched = true;
            } else if saved_tools.is_none() && anchor.is_some() {
                return None;
            }
            work.push(json!({ "tool": i }));
        }
        matched.then(|| {
            let answer = slice(&joined, start, Point(joined.len(), 0));
            json!({ "work": work, "answer": answer })
        })
    }
}

fn plain(block: &Value) -> String {
    fn inlines(value: &Value) -> String {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|span| span["s"].as_str())
            .collect()
    }
    match block["t"].as_str() {
        Some("ul" | "ol") => block["items"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, item)| {
                let mut text = inlines(item);
                for sub in block["subs"]
                    .get(i)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    text.push('\n');
                    text.push_str(&plain(sub));
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some("table") => block["cells"]
            .as_array()
            .or_else(|| block["rows"].as_array())
            .into_iter()
            .flatten()
            .map(|row| {
                row.as_array()
                    .into_iter()
                    .flatten()
                    .map(inlines)
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some("code" | "math") => block["s"].as_str().unwrap_or("").to_owned(),
        Some("quote") if block["blocks"].is_array() => block["blocks"].as_array().into_iter().flatten().map(plain).collect::<Vec<_>>().join("\n"),
        _ => inlines(&block["c"]),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Point(usize, usize);

impl Point {
    fn splits_math(self, blocks: &[&Value]) -> bool {
        if self.1 == 0 {
            return false;
        }
        let mut start = 0;
        blocks[self.0]["c"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|span| {
                let end = start + span["s"].as_str().unwrap_or("").len();
                let inside = span.get("m").is_some() && start < self.1 && self.1 < end;
                start = end;
                inside
            })
    }
}

fn slice(blocks: &[&Value], start: Point, end: Point) -> Vec<Value> {
    let stop = end.0 + usize::from(end.1 > 0);
    (start.0..stop)
        .map(|i| {
            let mut block = blocks[i].clone();
            let from = if i == start.0 { start.1 } else { 0 };
            let to = if i == end.0 { end.1 } else { usize::MAX };
            if from != 0 || to != usize::MAX {
                let mut at = 0;
                block["c"].as_array_mut().unwrap().retain_mut(|span| {
                    let text = span["s"].as_str().unwrap_or("");
                    // A zero-width citation belongs to the text immediately before it.
                    if span.get("cite").is_some() { return from < at && at <= to; }
                    let (lo, hi) = (
                        from.saturating_sub(at),
                        to.saturating_sub(at).min(text.len()),
                    );
                    at += text.len();
                    if lo >= hi {
                        return false;
                    }
                    if lo > 0 || hi < text.len() {
                        span["s"] = json!(&text[lo..hi]);
                    }
                    true
                });
            }
            block
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Trace {
        fn live(&self, blocks: &Value) -> Option<Value> { self.split(blocks, self.anchors.len(), None) }
    }

    fn para(text: &str) -> Value {
        json!({ "t": "p", "c": [{ "s": text }] })
    }

    fn record(trace: &mut Trace, tools: &mut Vec<Value>, index: u64, blocks: Value) {
        let mut event = json!({ "name": "read_file" });
        trace.record(
            &mut event,
            Anchor::read(&json!({ "replyIndex": index, "blocks": blocks })),
        );
        tools.push(event);
    }

    #[test]
    fn records_a_stream_position_and_reanchors_equal_text_at_the_block_boundary() {
        let mut trace = Trace {
            index: 2,
            ..Trace::default()
        };
        let mut tools = vec![];
        let mut blocks = json!([para("Read 🐱")]);
        record(&mut trace, &mut tools, 2, blocks.clone());
        assert_eq!(
            tools[0]["at"],
            json!({ "block": 0, "chars": 6, "replyIndex": 2 })
        );
        let split = trace.finish(&mut blocks, &mut tools, true).unwrap();
        assert_eq!(tools[0]["at"], json!({ "block": 1, "chars": 0 }));
        assert_eq!(
            split,
            json!({ "work": [{ "blocks": blocks }, { "tool": 0 }], "answer": [] })
        );
    }

    #[test]
    fn a_citation_stays_with_its_claim_at_a_tool_boundary() {
        let cite = json!({ "s": "", "cite": [1] });
        let p = json!({ "t": "p", "c": [{ "s": "a" }, cite, { "s": "b" }] });
        assert_eq!(slice(&[&p], Point(0, 0), Point(0, 1))[0]["c"][1], cite);
        assert_eq!(slice(&[&p], Point(0, 1), Point(1, 0)), [para("b")]);
    }

    #[test]
    fn splits_appended_text_inside_a_formatted_inline() {
        let mut trace = Trace::default();
        let mut tools = vec![];
        record(&mut trace, &mut tools, 0, json!([para("Read 🐱. ")]));
        assert_eq!(
            trace.live(&json!([para("Read 🐱. Then list. ")])).unwrap(),
            json!({
                "work": [{ "blocks": [para("Read 🐱. ")] }, { "tool": 0 }],
                "answer": [para("Then list. ")]
            })
        );
        record(
            &mut trace,
            &mut tools,
            0,
            json!([para("Read 🐱. Then list. ")]),
        );
        let formatted =
            |s: &str| json!({ "s": s, "b": 1, "i": 1, "code": 1, "href": "https://example.test/" });
        let p = |s: &str| json!({ "t": "p", "c": [formatted(s)] });
        let math = json!({ "s": "x", "m": ["mi", {}, "x"] });
        let mut blocks = json!([{ "t": "p", "c": [formatted("Read 🐱. Then list. Done "), math] }]);
        let live = trace.live(&blocks).unwrap();
        let split = trace.finish(&mut blocks, &mut tools, true).unwrap();
        assert_eq!(split, live);
        assert_eq!(tools[0]["at"], json!({ "block": 0, "chars": 8 }));
        assert_eq!(tools[1]["at"], json!({ "block": 0, "chars": 19 }));
        assert_eq!(
            split,
            json!({
                "work": [{ "blocks": [p("Read 🐱. ")] }, { "tool": 0 }, { "blocks": [p("Then list. ")] }, { "tool": 1 }],
                "answer": [{ "t": "p", "c": [formatted("Done "), math] }]
            })
        );
    }

    #[test]
    fn drops_rewritten_text_lookalikes_and_cuts_inside_math() {
        let mut trace = Trace {
            index: 1,
            ..Trace::default()
        };
        let mut tools = vec![];
        record(&mut trace, &mut tools, 1, json!([para("Read b")]));
        record(&mut trace, &mut tools, 0, json!([para("ab")]));
        record(&mut trace, &mut tools, 1, json!([para("a")]));
        let mut blocks = json!([{ "t": "p", "c": [{ "s": "ab", "m": ["mi", {}, "ab"] }] }]);
        assert!(trace.finish(&mut blocks, &mut tools, true).is_none());
        assert!(tools.iter().all(|event| event.get("at").is_none()));
    }

    #[test]
    fn spans_responses_from_the_same_send_and_keeps_unmatched_steps() {
        let before = json!([para("Before the card.")]);
        let mut trace = Trace {
            index: 2,
            earlier: vec![(1, before.clone())],
            ..Trace::default()
        };
        let mut tools = vec![];
        record(&mut trace, &mut tools, 1, before.clone());
        let mut blocks = json!([para("Answer.")]);
        assert_eq!(
            trace.live(&blocks).unwrap(),
            json!({ "work": [{ "blocks": before }, { "tool": 0 }], "answer": blocks })
        );
        record(&mut trace, &mut tools, 1, json!([para("Rewritten.")]));
        assert!(trace.live(&blocks).is_none());
        let split = trace.finish(&mut blocks, &mut tools, true).unwrap();
        assert_eq!(blocks, json!([para("Before the card."), para("Answer.")]));
        assert_eq!(
            split,
            json!({ "work": [{ "blocks": before }, { "tool": 0 }, { "tool": 1 }], "answer": [para("Answer.")] })
        );
        assert!(tools[1].get("at").is_none());
    }

    #[test]
    fn live_rejects_a_cut_inside_math_even_with_a_valid_earlier_cut() {
        let mut trace = Trace::default();
        let mut tools = vec![];
        let first = para("Start.");
        record(&mut trace, &mut tools, 0, json!([first]));
        record(&mut trace, &mut tools, 0, json!([first, para("a")]));
        let blocks = json!([first, { "t": "p", "c": [{ "s": "ab", "m": ["mi", {}, "ab"] }] }]);
        assert!(trace.live(&blocks).is_none());
    }

    #[test]
    fn old_replies_round_trip_without_positions_or_segments() {
        let stored = json!({ "role": "gemini", "blocks": [para("Answer.")], "tools": [{ "name": "read_file" }] });
        let reply: crate::store::Message = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(json!(reply), stored);
    }

    #[test]
    fn a_sentence_that_google_finishes_after_the_call_stays_whole() {
        for (before, after, rest) in [
            ("Checking the Node.js version", " first.", " first."), ("Reading main.rs", " and lib.rs. Both are fine.", " and lib.rs."),
            ("I'll read it.", " It is fine.", ""), ("Let me check", "The file is fine.", ""), ("One moment", "", ""), ("Looking at", " it", " it"),
        ] {
            assert_eq!(&after[..rest_of_sentence(before, after)], rest, "{before}|{after}");
        }
    }

    /// Gemini goes on after a card as a new reply without the lines of the one before (seen live 2026-12-31): each
    /// line keeps its place before its step, and none is lost.
    #[test]
    fn lines_before_a_card_keep_their_place() {
        let (mut trace, mut tools) = (Trace::default(), vec![]);
        let mut step = |trace: &mut Trace| { let mut event = json!({}); trace.record(&mut event, None); tools.push(event); };
        trace.set_live(&json!([para("I read a.")]));
        step(&mut trace);
        trace.set_live(&json!([para("I read a."), para("I fix it.")]));
        trace.next_reply();
        // The step of the card comes before Gemini says anything new.
        step(&mut trace);
        trace.set_live(&json!([para("I test it.")]));
        trace.next_reply();
        step(&mut trace);
        let mut blocks = json!([para("Done.")]);
        trace.set_live(&blocks);
        let all = json!([para("I read a."), para("I fix it."), para("I test it."), para("Done.")]);
        let split = json!({ "work": [{ "blocks": [para("I read a.")] }, { "tool": 0 }, { "blocks": [para("I fix it.")] }, { "tool": 1 },
            { "blocks": [para("I test it.")] }, { "tool": 2 }], "answer": [para("Done.")] });
        assert_eq!(trace.live_text().unwrap(), (all.clone(), Some(split.clone())));
        assert_eq!((trace.finish(&mut blocks, &mut tools, true).unwrap(), blocks), (split, all));
        // Also without a step no word is lost.
        let mut trace = Trace::default();
        trace.set_live(&json!([para("I ask first.")]));
        trace.next_reply();
        let mut blocks = json!([]);
        assert_eq!((trace.finish(&mut blocks, &mut [], true), blocks), (None, json!([para("I ask first.")])));
    }

    #[test]
    fn a_step_folds_the_line_before_it_as_it_is_recorded() {
        let mut trace = Trace::default();
        trace.set_live(&json!([para("Reading a.txt.")]));
        trace.record(&mut json!({}), None);
        assert_eq!(
            trace.live_split().unwrap(),
            json!({ "work": [{ "blocks": [para("Reading a.txt.")] }, { "tool": 0 }], "answer": [] })
        );
    }
}

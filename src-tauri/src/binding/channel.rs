#[cfg(test)]
use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
pub(crate) const MAX_FRAME: usize = 1024 * 1024;
#[cfg(test)]
const MARKER: &[u8] = b"Connecting to {tool_logo_placeholder} {tool_name_placeholder}";
#[cfg(test)]
const CONNECTOR_PREFIX: &[u8] = b"custom_mcp__";

pub(crate) struct Record<'a> {
    pub position: (u64, usize),
    pub counter: u64,
    pub conversation: &'a str,
    pub reply: &'a str,
    /// A call that comes now, through this entry.
    pub entry: Option<usize>,
    /// The result of a call through this entry is back at Gemini.
    pub delivered: Option<usize>,
}

/// WebChannel sends JSON arrays, optionally preceded by a decimal length and newline.
/// Only an incomplete frame remains between callbacks.
#[cfg(test)]
pub(crate) struct Decoder {
    titles: Arc<[String; crate::server::MAX_ENTRIES]>,
    frame: Vec<u8>,
    length: Option<usize>,
    prefixed: bool,
    depth: usize,
    quoted: bool,
    escaped: bool,
}

#[cfg(test)]
impl Decoder {
    pub fn new(titles: Arc<[String; crate::server::MAX_ENTRIES]>) -> Self {
        Self { titles, frame: Vec::new(), length: None, prefixed: false, depth: 0, quoted: false, escaped: false }
    }


    pub fn feed(
        &mut self,
        bytes: &[u8],
        mut record_callback: impl FnMut(Record<'_>),
    ) -> Result<(), ()> {
        for &byte in bytes {
            if self.frame.is_empty() && !self.prefixed {
                if byte.is_ascii_digit() {
                    let length = self.length.unwrap_or(0) * 10 + usize::from(byte - b'0');
                    if length > MAX_FRAME {
                        return Err(());
                    }
                    self.length = Some(length);
                    continue;
                }
                if self.length.is_some() {
                    if byte != b'\n' || self.length == Some(0) {
                        return Err(());
                    }
                    self.prefixed = true;
                    continue;
                }
                if byte.is_ascii_whitespace() {
                    continue;
                }
                if byte != b'[' {
                    return Err(());
                }
            }
            if self.frame.len() == MAX_FRAME {
                return Err(());
            }
            self.frame.push(byte);
            match byte {
                _ if self.escaped => self.escaped = false,
                b'\\' if self.quoted => self.escaped = true,
                b'"' => self.quoted = !self.quoted,
                _ if self.quoted => {}
                b'[' => self.depth += 1,
                b']' => self.depth = self.depth.checked_sub(1).ok_or(())?,
                _ => {}
            }
            if self.prefixed {
                // A declared ASCII channel frame can include trailing JSON whitespace.
                if self.frame.len() != self.length.unwrap() {
                    continue;
                }
                self.length = None;
                self.prefixed = false;
            } else if self.depth != 0 {
                continue;
            }
            let frame = std::mem::take(&mut self.frame);
            let Ok(envelopes) = serde_json::from_slice::<Vec<(u64, Vec<Value>)>>(&frame) else {
                // A forward-channel POST answers with a bare acknowledgement, e.g. [1,23,0].
                serde_json::from_slice::<Vec<u64>>(&frame).map_err(|_| ())?;
                continue;
            };
            for (sequence, values) in envelopes {
                for (index, value) in values.iter().enumerate() {
                    let Some(payload) = value.as_str() else {
                        continue;
                    };
                    let Ok(bytes) = STANDARD.decode(payload) else {
                        continue;
                    };
                    if let Some(fields) = record(&bytes, (sequence, index), self.titles.as_ref()) {
                        record_callback(fields);
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl Default for Decoder {
    fn default() -> Self { Self::new(Arc::new(std::array::from_fn(crate::server::name))) }
}

pub(crate) fn is_hex_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

// Walk only the observed schema. Other length-delimited values include user
// text and location and must never be interpreted as nested tool metadata.
#[cfg(test)]
fn record<'a>(bytes: &'a [u8], position: (u64, usize), titles: &[String]) -> Option<Record<'a>> {
    let envelope = message(bytes, &[2])?;
    let Wire::Number(counter) = field(envelope, 1)? else {
        return None;
    };
    let response = message(envelope, &[7, 1])?;
    let outer_reply = message(response, &[2, 1])?;
    let detail = message(response, &[4, 4])?;
    let ids = message(detail, &[2])?;
    let conversation = wire_id(message(ids, &[1])?, b"c_")?;
    let inner_reply = message(ids, &[2])?;
    if inner_reply != outer_reply {
        return None;
    }
    let reply = wire_id(inner_reply, b"r_")?;
    let told = |status| message(detail, &[7, 2]).and_then(|tool| announced_entry(tool, status, titles));
    Some(Record {
        position,
        counter,
        conversation,
        reply,
        entry: told(1),
        delivered: told(4),
    })
}

#[cfg(test)]
fn announced_entry(tool: &[u8], status: u64, titles: &[String]) -> Option<usize> {
    if !matches!(field(tool, 3)?, Wire::Number(n) if n == status) {
        return None;
    }
    let connector = message(tool, &[1])?.strip_prefix(CONNECTOR_PREFIX)?;
    if connector.is_empty()
        || !connector
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let display = message(tool, &[2])?;
    if message(display, &[6])? != MARKER {
        return None;
    }
    let title = message(display, &[3])?;
    let mut matching = titles.iter().enumerate().filter(|(_, saved)| title == saved.as_bytes());
    let (entry, _) = matching.next()?;
    matching.next().is_none().then_some(entry)
}

#[cfg(test)]
enum Wire<'a> {
    Bytes(&'a [u8]),
    Number(u64),
    Other,
}

#[cfg(test)]
fn message<'a>(mut bytes: &'a [u8], path: &[u64]) -> Option<&'a [u8]> {
    for &tag in path {
        let Wire::Bytes(value) = field(bytes, tag)? else {
            return None;
        };
        bytes = value;
    }
    Some(bytes)
}

// Reject duplicate singular fields, including duplicate ancestors. Combining
// siblings from different candidate messages could invent an announcement.
#[cfg(test)]
fn field(mut bytes: &[u8], tag: u64) -> Option<Wire<'_>> {
    let mut result = None;
    while !bytes.is_empty() {
        let key = varint(&mut bytes)?;
        if !(1..1 << 29).contains(&(key >> 3)) {
            return None;
        }
        let value = match key & 7 {
            0 => Wire::Number(varint(&mut bytes)?),
            2 => {
                let n = usize::try_from(varint(&mut bytes)?).ok()?;
                Wire::Bytes(take(&mut bytes, n)?)
            }
            _ => {
                skip_field(&mut bytes, key, 0)?;
                Wire::Other
            }
        };
        if key >> 3 == tag && result.replace(value).is_some() {
            return None;
        }
    }
    result
}

#[cfg(test)]
fn wire_id<'a>(value: &'a [u8], prefix: &[u8]) -> Option<&'a str> {
    let id = std::str::from_utf8(value.strip_prefix(prefix)?).ok()?;
    is_hex_id(id).then_some(id)
}

#[cfg(test)]
fn take<'a>(bytes: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (value, rest) = bytes.split_at_checked(length)?;
    *bytes = rest;
    Some(value)
}

#[cfg(test)]
fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let byte = take(bytes, 1)?[0];
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
fn skip_field(bytes: &mut &[u8], key: u64, depth: usize) -> Option<()> {
    match key & 7 {
        0 => {
            varint(bytes)?;
        }
        1 => {
            take(bytes, 8)?;
        }
        2 => {
            let length = usize::try_from(varint(bytes)?).ok()?;
            take(bytes, length)?;
        }
        3 if depth < 16 => loop {
            let child = varint(bytes)?;
            if child & 7 == 4 {
                return (child >> 3 == key >> 3).then_some(());
            }
            skip_field(bytes, child, depth + 1)?;
        },
        5 => {
            take(bytes, 4)?;
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn part(tag: u8, value: &[u8]) -> Vec<u8> {
        let mut bytes = vec![tag << 3 | 2];
        let mut n = value.len();
        while n >= 128 {
            bytes.push(n as u8 | 128);
            n >>= 7;
        }
        bytes.push(n as u8);
        bytes.extend(value);
        bytes
    }

    fn tool(entry: usize, status: u8) -> Vec<u8> {
        titled_tool(&crate::server::name(entry), status)
    }

    fn titled_tool(title: &str, status: u8) -> Vec<u8> {
        let display = [
            part(3, title.as_bytes()),
            part(6, MARKER),
        ]
        .concat();
        [
            part(1, b"custom_mcp__abcdef"),
            part(2, &display),
            vec![24, status],
        ]
        .concat()
    }

    fn packet(c: &str, r: &str, header_reply: &str, extra: Vec<u8>, counter: u8) -> Vec<u8> {
        let ids = [
            part(1, format!("c_{c}").as_bytes()),
            part(2, format!("r_{r}").as_bytes()),
        ]
        .concat();
        let detail = [part(2, &ids), extra].concat();
        let response = [
            part(2, &part(1, format!("r_{header_reply}").as_bytes())),
            part(4, &part(4, &detail)),
        ]
        .concat();
        assert!(counter < 128);
        part(
            2,
            &[vec![8, counter], part(7, &part(1, &response))].concat(),
        )
    }

    pub fn fixture(c: &str, r: &str, entry: Option<usize>, counter: u8) -> String {
        let extra = entry.map_or_else(
            || part(9, MARKER),
            |entry| part(7, &part(2, &tool(entry, 1))),
        );
        STANDARD.encode(packet(c, r, r, extra, counter))
    }

    /// The result of a call through `entry` is back.
    pub fn result(c: &str, r: &str, entry: usize, counter: u8) -> String {
        STANDARD.encode(packet(c, r, r, part(7, &part(2, &tool(entry, 4))), counter))
    }

    #[test]
    fn decodes_split_frames_and_multiple_messages_in_order() {
        let json = serde_json::json!([
            [7, [fixture("abcd", "1234", None, 3)]],
            [8, ["noop"]],
            [9, [fixture("abcd", "1234", Some(1), 5)]]
        ])
        .to_string();
        // The forward-channel acknowledgement between frames carries no records.
        let framed = format!(
            "9\n[1,23,0]\n{}\n{json}{}",
            json.len(),
            serde_json::json!([[10, [fixture("cafe", "1111", Some(0), 6)]]])
        );
        let mut seen = Vec::new();
        let mut decoder = Decoder::default();
        for chunk in framed.as_bytes().chunks(5) {
            decoder
                .feed(chunk, |r| {
                    seen.push((r.conversation.to_string(), r.reply.to_string(), r.entry))
                })
                .unwrap();
        }
        assert_eq!(
            seen,
            [
                ("abcd".into(), "1234".into(), None),
                ("abcd".into(), "1234".into(), Some(1)),
                ("cafe".into(), "1111".into(), Some(0))
            ]
        );
        assert!(decoder.frame.is_empty());
    }

    #[test]
    fn only_the_calling_status_at_its_exact_path_can_authorize() {
        let titles = std::array::from_fn::<_, { crate::server::MAX_ENTRIES }, _>(crate::server::name);
        let calling = tool(0, 1);
        for extra in [
            part(7, &part(2, &tool(0, 5))),
            part(9, &part(2, &calling)),
            part(9, MARKER),
            part(7, &part(2, &[calling.clone(), vec![24, 5]].concat())),
        ] {
            assert_eq!(
                record(&packet("aa", "bb", "bb", extra, 5), (7, 0), &titles)
                    .unwrap()
                    .entry,
                None
            );
        }
        assert!(record(
            &packet("aa", "bb", "cc", part(7, &part(2, &calling)), 5),
            (7, 0), &titles
        )
        .is_none());
        assert!(field(&[18, 200], 2).is_none());
        for invalid in [b"1\n[]".as_slice(), b"99[]", b"1\n]", b"999999999999\n"] {
            assert!(Decoder::default()
                .feed(invalid, |_| unreachable!())
                .is_err());
        }
        assert!(Decoder::default()
            .feed(b"<html>", |_| unreachable!())
            .is_err());
        let mut decoder = Decoder::default();
        assert!(decoder
            .feed(&vec![b'['; MAX_FRAME + 1], |_| unreachable!())
            .is_err());
    }

    #[test]
    fn matches_only_the_configured_title_for_an_entry() {
        let legacy = crate::server::legacy_title(1);
        let new = crate::server::name(1);
        let old_call = titled_tool(&legacy, 1);
        let new_call = titled_tool(&new, 1);
        let mut titles = vec![crate::server::name(0), legacy];
        assert_eq!(announced_entry(&old_call, 1, &titles), Some(1));
        assert_eq!(announced_entry(&new_call, 1, &titles), None);
        titles[1] = new.clone();
        assert_eq!(announced_entry(&old_call, 1, &titles), None);
        assert_eq!(announced_entry(&new_call, 1, &titles), Some(1));
        titles[0] = new;
        assert_eq!(announced_entry(&new_call, 1, &titles), None);
    }
}

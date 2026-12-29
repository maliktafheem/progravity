//! The mode a chat keeps as its own (`store::Chat::permission`): what the user chose there. A running turn
//! has its own copy (`Run::permission`), so a schedule or the local bridge can work in another mode without
//! changing the chat's.
use super::{store::Chat, Permission};

impl Permission {
    /// The mode a chat starts in when the user did not choose it there: never Auto or Full access.
    fn careful(self) -> Self {
        if self.rank() > Self::AcceptEdits.rank() { Self::Ask } else { self }
    }
}

impl Chat {
    /// A chat saved before chats kept a mode goes on in the one its last reply had. Full access is chosen
    /// again, and a reply too old to say its mode counts as Ask first. Without a reply it has none yet.
    pub(crate) fn adopt_mode(&mut self) {
        if self.permission.is_some() || self.parent.is_some() || self.harness_run.is_some() { return; }
        if let Some(reply) = self.messages.iter().rfind(|m| m.role == "gemini") {
            self.choose_mode(match &reply.receipt {
                Some(receipt) if receipt.mode != Permission::FullAccess => receipt.mode,
                _ => Permission::Ask,
            });
        }
    }

    /// The chat's first message settles its mode. One that no user wrote (`background`) leaves it careful.
    pub(crate) fn start_mode(&mut self, turn: Permission, background: bool) {
        if self.parent.is_some() || self.harness_run.is_some() { return; }
        self.permission.get_or_insert(if background { turn.careful() } else { turn });
    }

    /// `mode`, held to the chat's own when that is stricter: for a message that the app sends by itself in the mode
    /// it was given earlier.
    pub(crate) fn held(&self, mode: Permission) -> Permission {
        self.permission.filter(|own| own.rank() < mode.rank()).unwrap_or(mode)
    }

    /// The user chose `mode` for this chat. What waits in it (their messages, an open question) goes in a
    /// stricter mode too, never in a looser one than it was sent with.
    pub(crate) fn choose_mode(&mut self, mode: Permission) {
        self.permission = Some(mode);
        self.input.hold_to(mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;
    use serde_json::{json, Value};
    use Permission::{AcceptEdits, Ask, Auto, FullAccess, Plan};

    fn mode_of(id: &str) -> Option<Permission> { store::chat(id).unwrap().permission }

    #[test]
    fn a_chat_from_before_goes_on_in_its_last_replys_mode_and_never_in_full_access() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        let reply = |mode: Value| json!({ "role": "gemini", "id": "r", "text": "", "blocks": [],
            "receipt": { "mode": mode, "input_sha256": "", "attempts": [], "delivery": "delivered" } });
        let user = || json!({ "role": "user", "text": "Hello" });
        let chat = |id: &str, messages: Vec<Value>, more: Value| {
            let mut chat = json!({ "id": id, "project": "p", "title": id, "url": null, "updated": 1, "messages": messages });
            chat.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            chat
        };
        let none = || json!({});
        let chats = [
            (chat("plan", vec![user(), reply(json!("auto")), user(), reply(json!("plan"))], none()), Some(Plan)),
            (chat("ask", vec![user(), reply(json!("ask"))], none()), Some(Ask)),
            (chat("edits", vec![user(), reply(json!("accept_edits"))], none()), Some(AcceptEdits)),
            (chat("auto", vec![user(), reply(json!("full_access")), user(), reply(json!("auto"))], none()), Some(Auto)),
            (chat("full", vec![user(), reply(json!("full_access"))], none()), Some(Ask)),
            // A mode this version does not know, then a reply from before receipts.
            (chat("newer", vec![user(), reply(json!("boundless"))], none()), Some(Plan)),
            (chat("old", vec![user(), json!({ "role": "gemini", "text": "Hi" })], none()), Some(Ask)),
            // No reply yet: it starts like a new chat.
            (chat("empty", vec![], none()), None),
            // The chat's own mode counts, not what its last reply ran in.
            (chat("own", vec![user(), reply(json!("auto"))], json!({ "permission": "ask" })), Some(Ask)),
            (chat("chosen", vec![user(), reply(json!("plan"))], json!({ "permission": "full_access" })), Some(FullAccess)),
            (chat("unknown", vec![user(), reply(json!("auto"))], json!({ "permission": "boundless" })), Some(Plan)),
            (chat("worker", vec![user(), reply(json!("auto"))], json!({ "parent": "auto" })), None),
        ];
        let saved = json!({ "projects": [{ "id": "p", "name": "p", "path": dir.path() }], "chats": chats.iter().map(|(c, _)| c).collect::<Vec<_>>() });
        std::fs::write(&path, saved.to_string()).unwrap();
        store::load(path.clone()).unwrap();
        for (chat, mode) in &chats {
            let id = chat["id"].as_str().unwrap();
            assert_eq!(mode_of(id), *mode, "{id}");
            if let Some(shown) = store::chat_list().iter().find(|c| c["id"] == id) {
                assert_eq!(shown["permission"], json!(mode), "the sidebar's {id}");
            }
        }
        // A later reply in another mode (a schedule's) does not change what was found once.
        store::save_chats().unwrap();
        store::update_chat("plan", |c| { c.messages.last_mut().unwrap().receipt.as_mut().unwrap().mode = Auto; Ok(()) }).unwrap();
        store::load(path).unwrap();
        assert_eq!(mode_of("plan"), Some(Plan));
    }

    #[test]
    fn a_chat_that_continues_another_keeps_its_mode() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        store::load(path.clone()).unwrap();
        let project = store::add_project(dir.path().display().to_string()).id;
        let source = store::start_turn(None, &[], None, &project, "First", [
            store::Message { role: "user".into(), ..Default::default() },
            store::Message { role: "gemini".into(), id: "r".into(), receipt: Some(super::super::receipt::Receipt::new(Plan, "")), ..Default::default() },
        ], None).unwrap();
        assert_eq!(mode_of(&source), Some(Plan), "the first message settles it");
        store::update_chat_atomic(&source, |c| { c.choose_mode(FullAccess); Ok(()) }).unwrap();
        let fork = super::super::fork_at(&store::chat(&source).unwrap(), "What was done.".into(), None).unwrap();
        assert_eq!(fork.permission, Some(FullAccess));
        store::update_chat_atomic(&source, |c| { c.choose_mode(Ask); Ok(()) }).unwrap();
        store::load(path).unwrap();
        assert_eq!((mode_of(&source), mode_of(&fork.id)), (Some(Ask), Some(FullAccess)), "each its own, also after a restart");
    }
}

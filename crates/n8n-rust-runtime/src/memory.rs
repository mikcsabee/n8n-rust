//! The per-run chat memory: n8n's `bufferWindowMemory` sub-node and the
//! stored-history conversions the flows use.

use serde::{Deserialize, Serialize};

use crate::error::MessageError;
use crate::llm::Msg;

/// n8n's `memoryBufferWindow`: `k` pairs of turns, held in order. One
/// instance per flow run, shared by the agent steps that reference the same
/// session key in the original flow.
#[derive(Debug, Default)]
pub struct WindowMemory {
    k: usize,
    msgs: Vec<Msg>,
}

impl WindowMemory {
    pub fn new(k: usize) -> Self {
        Self {
            k,
            msgs: Vec::new(),
        }
    }

    /// Records one exchange. The runtime saves both messages unconditionally;
    /// the empty-output guard lives in the agent helper that calls this.
    pub fn save(&mut self, input: &str, output: &str) {
        self.msgs.push(Msg::user(input));
        self.msgs.push(Msg::assistant(output));
    }

    /// The last `k` pairs (`2k` messages).
    pub fn load(&self) -> Vec<Msg> {
        let take = self.msgs.len().saturating_sub(2 * self.k);
        self.msgs[take..].to_vec()
    }
}

/// One entry of the flow input's `memory` array (n8n's stored chat history).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryItem {
    #[serde(default)]
    pub r#type: String,
    pub message: String,
}

/// Maps stored memory items to chat messages, mirroring n8n's MemoryManager
/// insert (`user` → Human, `ai` → AI, `system` → System). An unknown type is
/// an error, like n8n's missing `templateMapper[message.type]` lookup.
pub fn to_msgs(items: &[MemoryItem]) -> Result<Vec<Msg>, MessageError> {
    items
        .iter()
        .map(|item| match item.r#type.as_str() {
            "user" => Ok(Msg::user(&item.message)),
            "ai" => Ok(Msg::assistant(&item.message)),
            "system" => Ok(Msg::system(&item.message)),
            other => Err(MessageError(format!("Unknown message type: {other}"))),
        })
        .collect()
}

/// One group of n8n's `simplifyMessages`: consecutive messages with distinct
/// roles fold into one group keyed by role; a role repeat starts a new group.
/// `None` marks the key absent, as the JS objects omit it.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct Group {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<String>,
}

impl Group {
    /// Sets the message's role key, returning `false` (start a new group)
    /// when the key is already taken — the JS `messageType in currentGroup`
    /// check, applied to every role including `system`.
    fn set(&mut self, msg: &Msg) -> bool {
        let slot = match msg.role {
            crate::llm::Role::System => &mut self.system,
            crate::llm::Role::User => &mut self.human,
            crate::llm::Role::Assistant => &mut self.ai,
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some(msg.content.clone());
        true
    }
}

/// The `simplifyMessages` port: walks the messages in order and starts a new
/// group whenever a message role repeats. Alternating history yields
/// `{human, ai}` pairs; odd history yields a group without `ai` — kept for
/// n8n parity.
/// The memoryManager load node's output item: the grouped `messages` and
/// their count, in the n8n shape.
pub fn group_messages_value(messages: &[Msg]) -> serde_json::Value {
    let groups = group_messages(messages);
    serde_json::json!({
        "messages": groups,
        "messagesCount": groups.len(),
    })
}

pub fn group_messages(messages: &[Msg]) -> Vec<Group> {
    let mut result: Vec<Group> = Vec::new();
    let mut current = Group::default();
    let mut open = false;
    for message in messages {
        if open && !current.set(message) {
            result.push(std::mem::take(&mut current));
        }
        open = true;
        current.set(message);
    }
    if open {
        result.push(current);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_of_five_pairs() {
        let mut memory = WindowMemory::new(5);
        for i in 0..7 {
            memory.save(&format!("in{i}"), &format!("out{i}"));
        }
        let loaded = memory.load();
        // 7 pairs stored, 5-pair window: 10 messages, from pair 2 onward.
        assert_eq!(loaded.len(), 10);
        assert_eq!(loaded[0], Msg::user("in2"));
        assert_eq!(loaded[9], Msg::assistant("out6"));
    }

    #[test]
    fn window_empty_before_any_save() {
        let memory = WindowMemory::new(5);
        assert!(memory.load().is_empty());
    }

    #[test]
    fn to_msgs_maps_types() {
        let msgs = to_msgs(&[
            MemoryItem {
                r#type: "user".into(),
                message: "hi".into(),
            },
            MemoryItem {
                r#type: "ai".into(),
                message: "hello".into(),
            },
            MemoryItem {
                r#type: "system".into(),
                message: "sys".into(),
            },
        ])
        .expect("known types");
        assert_eq!(msgs[0], Msg::user("hi"));
        assert_eq!(msgs[1], Msg::assistant("hello"));
        assert_eq!(msgs[2], Msg::system("sys"));
    }

    #[test]
    fn to_msgs_unknown_type_is_an_error() {
        let error = to_msgs(&[MemoryItem {
            r#type: "bogus".into(),
            message: "x".into(),
        }])
        .expect_err("unknown type");
        assert_eq!(error.0, "Unknown message type: bogus");
    }

    #[test]
    fn group_messages_alternating() {
        let msgs = vec![
            Msg::user("u1"),
            Msg::assistant("a1"),
            Msg::user("u2"),
            Msg::assistant("a2"),
        ];
        let groups = group_messages(&msgs);
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0],
            Group {
                system: None,
                human: Some("u1".into()),
                ai: Some("a1".into())
            }
        );
        assert_eq!(
            groups[1],
            Group {
                system: None,
                human: Some("u2".into()),
                ai: Some("a2".into())
            }
        );
    }

    #[test]
    fn group_messages_odd_history() {
        let msgs = vec![Msg::user("u1"), Msg::assistant("a1"), Msg::user("u2")];
        let groups = group_messages(&msgs);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1].human.as_deref(), Some("u2"));
        assert_eq!(groups[1].ai, None);
    }

    #[test]
    fn group_messages_empty() {
        assert!(group_messages(&[]).is_empty());
    }

    #[test]
    fn group_messages_repeated_role_starts_new_group() {
        let msgs = vec![Msg::user("u1"), Msg::user("u2")];
        let groups = group_messages(&msgs);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].human.as_deref(), Some("u1"));
        assert_eq!(groups[1].human.as_deref(), Some("u2"));
    }

    #[test]
    fn group_messages_leading_system_joins_the_group() {
        // The JS loop sets currentGroup[messageType] for every type it sees,
        // "system" included, so a leading system message shares the group
        // with the messages that follow.
        let msgs = vec![Msg::system("sys"), Msg::user("u1"), Msg::assistant("a1")];
        let groups = group_messages(&msgs);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].system.as_deref(), Some("sys"));
        assert_eq!(groups[0].human.as_deref(), Some("u1"));
        assert_eq!(groups[0].ai.as_deref(), Some("a1"));
    }
}

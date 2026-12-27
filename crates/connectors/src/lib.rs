//! Message adapters for authenticated bot transports. No endpoint in this crate
//! accepts HTTP callbacks. The transport must verify the peer, credentials,
//! freshness and subscription before handing off a frame.

use serde_json::{Value, json};
use ticket_application::{
    BotId, Delivery, Error, Incoming, Notice, OrgId, Organization, Platform, Reply,
};

/// Authenticated long-connection workers for organization-installed bots.
pub mod bots;

/// Private GitHub repository synchronization and local model matching.
pub mod github;

/// A private message body. Use the platform's direct messaging endpoint.
pub struct DirectMessage {
    /// Acknowledge only after the platform confirms delivery.
    pub receipt: Notice,
    /// WeCom send frame body, Feishu Open ID payload or DingTalk user batch body.
    pub body: Value,
}

/// Configuration supplied by the host from its per-organization installation.
/// Never reconstruct this value from the message being processed.
#[derive(Clone, Copy)]
pub enum Connection<'a> {
    /// Dedicated WeCom intelligent bot subscription limited to group mentions.
    /// The group frame has no separate mention flag, so all-message feeds are unsupported.
    WeComMentions {
        /// Authenticated bot ID.
        bot_id: &'a str,
    },
    /// Feishu app installation and its bot identity in the specific tenant.
    Feishu {
        /// App ID.
        app_id: &'a str,
        /// Expected tenant key.
        tenant: &'a str,
        /// Bot's own open ID.
        bot_open_id: &'a str,
    },
    /// DingTalk internal app with a robot Stream subscription.
    DingTalk {
        /// Robot code.
        robot_code: &'a str,
        /// Corporate ID of the organization.
        corp_id: &'a str,
    },
}

/// A platform subscription belongs to one organization, even for a multi-tenant app.
pub struct Installation<'a> {
    org: OrgId,
    connection: Connection<'a>,
}

/// Owned send instruction. Release the organization lock before network I/O.
pub struct Push {
    /// Pass this exact receipt back to the same organization after provider success.
    pub receipt: Delivery,
    /// Platform request body including the original conversation, never credentials.
    /// For WeCom this is the body of a send-message frame. Feishu uses
    /// `receive_id_type=chat_id`. DingTalk uses the group message API.
    pub body: Value,
}

fn field<'a>(data: &'a Value, path: &str) -> Result<&'a str, Error> {
    data.pointer(path)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid)
}

fn require(matched: bool) -> Result<(), Error> {
    if matched {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}

fn wecom_command(text: &str) -> &str {
    // The display mention is syntax. The authenticated connection and
    // envelope identify the app, group and sender.
    let text = text.trim_start();
    if let Some((name, command)) = text
        .strip_prefix('@')
        .and_then(|mention| mention.split_once(char::is_whitespace))
        && !name.is_empty()
    {
        return command.trim_start();
    }
    text
}

impl<'a> Installation<'a> {
    /// Binds the trusted connection to its configured organization.
    #[must_use]
    pub fn new(org: OrgId, connection: Connection<'a>) -> Self {
        Self { org, connection }
    }

    fn identity(&self) -> (Platform, String) {
        match self.connection {
            Connection::WeComMentions { bot_id } => (Platform::WeCom, bot_id.to_owned()),
            Connection::Feishu { app_id, tenant, .. } => {
                (Platform::Feishu, format!("{tenant}/{app_id}"))
            }
            Connection::DingTalk {
                robot_code,
                corp_id,
            } => (Platform::DingTalk, format!("{corp_id}/{robot_code}")),
        }
    }

    /// Parses a WeCom callback frame, Feishu v2 event, or DingTalk Stream
    /// chatbot data payload, **after** the transport authenticated the sender.
    /// Routes by the host's installation, never by an organization ID in JSON.
    ///
    /// # Errors
    /// Rejects unknown formats, non-mentions, foreign installations, unbound
    /// users and unauthorized commands. No raw provider errors are returned.
    pub fn receive(&self, org: &mut Organization, bytes: &[u8]) -> Result<Reply, Error> {
        self.dispatch(org.id(), bytes, |input| org.receive(input))
    }

    fn dispatch<T>(
        &self,
        org: OrgId,
        bytes: &[u8],
        mut handle_event: impl FnMut(Incoming<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        require(org == self.org)?;
        if bytes.len() > 64 * 1024 {
            return Err(Error::Invalid);
        }
        let data: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        let (platform, app) = self.identity();
        let mut handle = |chat: &str, sender: &str, message: &str, text: &str| {
            handle_event(Incoming {
                platform,
                app: &app,
                chat,
                sender,
                message,
                text,
                mentioned: true,
            })
        };
        match self.connection {
            Connection::WeComMentions { bot_id } => {
                require(
                    field(&data, "/cmd")? == "aibot_msg_callback"
                        && field(&data, "/body/aibotid")? == bot_id
                        && field(&data, "/body/chattype")? == "group"
                        && field(&data, "/body/msgtype")? == "text",
                )?;
                let sender = field(&data, "/body/from/userid")?;
                require(sender != bot_id)?;
                handle(
                    field(&data, "/body/chatid")?,
                    sender,
                    field(&data, "/body/msgid")?,
                    wecom_command(field(&data, "/body/text/content")?),
                )
            }
            Connection::DingTalk {
                robot_code,
                corp_id,
            } => {
                require(
                    field(&data, "/robotCode")? == robot_code
                        && field(&data, "/chatbotCorpId")? == corp_id
                        && field(&data, "/senderCorpId")? == corp_id
                        && field(&data, "/conversationType")? == "2"
                        && field(&data, "/msgtype")? == "text"
                        && data["isInAtList"] == true
                        && field(&data, "/senderId")? != field(&data, "/chatbotUserId")?,
                )?;
                handle(
                    field(&data, "/conversationId")?,
                    field(&data, "/senderStaffId")?,
                    field(&data, "/msgId")?,
                    field(&data, "/text/content")?,
                )
            }
            Connection::Feishu {
                app_id,
                tenant,
                bot_open_id,
            } => {
                require(
                    field(&data, "/schema")? == "2.0"
                        && field(&data, "/header/app_id")? == app_id
                        && field(&data, "/header/tenant_key")? == tenant
                        && field(&data, "/header/event_type")? == "im.message.receive_v1"
                        && field(&data, "/event/sender/sender_type")? == "user"
                        && field(&data, "/event/sender/tenant_key")? == tenant
                        && field(&data, "/event/message/chat_type")? == "group"
                        && field(&data, "/event/message/message_type")? == "text",
                )?;
                let sender = field(&data, "/event/sender/sender_id/open_id")?;
                require(sender != bot_open_id)?;
                let mention = data["event"]["message"]["mentions"]
                    .as_array()
                    .and_then(|items| items.iter().find(|m| m["id"]["open_id"] == bot_open_id))
                    .ok_or(Error::Forbidden)?;
                let key = field(mention, "/key")?;
                let content: Value = serde_json::from_str(field(&data, "/event/message/content")?)
                    .map_err(|_| Error::Invalid)?;
                let text = field(&content, "/text")?
                    .trim_start()
                    .strip_prefix(key)
                    .filter(|s| s.starts_with(char::is_whitespace))
                    .ok_or(Error::Forbidden)?;
                handle(
                    field(&data, "/event/message/chat_id")?,
                    sender,
                    field(&data, "/event/message/message_id")?,
                    text.trim_start(),
                )
            }
        }
    }

    /// Returns only work for the current tenant, platform and application.
    /// A failed send remains pending until acknowledged or access is revoked.
    #[must_use]
    pub fn next_push(&self, org: &Organization, bot: BotId) -> Option<Push> {
        if org.id() != self.org {
            return None;
        }
        let (receipt, route, reply) = org.pending(bot)?;
        let (platform, app) = self.identity();
        if route.platform != platform || route.app != app {
            return None;
        }
        Some(Push {
            receipt,
            body: self.group_body(&route.chat, reply),
        })
    }

    fn group_body(&self, chat: &str, reply: Reply) -> Value {
        let text = reply.to_string();
        match self.connection {
            Connection::WeComMentions { .. } => json!({
                "chatid": chat,
                "msgtype": "markdown",
                "markdown": {"content": text}
            }),
            Connection::Feishu { .. } => json!({
                "receive_id": chat,
                "msg_type": "text",
                "content": json!({"text": text}).to_string()
            }),
            Connection::DingTalk { robot_code, .. } => json!({
                "robotCode": robot_code,
                "openConversationId": chat,
                "msgKey": "sampleText",
                "msgParam": json!({"content": text}).to_string()
            }),
        }
    }

    /// Builds a direct message to the member, never to the original group.
    /// Feishu requires receive_id_type=open_id. DingTalk uses batchSend.
    #[must_use]
    pub fn next_direct(&self, org: &Organization, bot: BotId) -> Option<DirectMessage> {
        if org.id() != self.org {
            return None;
        }
        let (receipt, route, sender, text) = org.next_notice(bot)?;
        let (platform, app) = self.identity();
        if route.platform != platform || route.app != app {
            return None;
        }
        let body = match self.connection {
            Connection::WeComMentions { .. } => json!({
                "chatid": sender, "msgtype": "markdown", "markdown": {"content":text}
            }),
            Connection::Feishu { .. } => json!({
                "receive_id":sender,"msg_type":"text","content":json!({"text":text}).to_string()
            }),
            Connection::DingTalk { robot_code, .. } => json!({
                "robotCode":robot_code,"userIds":[sender],"msgKey":"sampleText",
                "msgParam":json!({"content":text}).to_string()
            }),
        };
        Some(DirectMessage { receipt, body })
    }
}

//! A request/reply link over the OPO service: subscribe, HELLO, then matched requests.

use crate::args::{Target, format_duration};
use crate::commands::{bounded, check_write_mode, select, write_once};
use bluevia_core::*;
use bluevia_opo as opo;
use futures_util::StreamExt;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// Whether the device offers the OPO service.
pub fn has_service(services: &[Service<'_>]) -> bool {
    let service = Uuid::from_u128(opo::SERVICE);
    services.iter().any(|s| s.uuid == service)
}

pub struct OpoLink<'a> {
    command: &'a dyn Characteristic,
    replies: Events<'a, Vec<u8>>,
    limit: Duration,
}

impl<'a> OpoLink<'a> {
    /// Subscribes to replies, then sends HELLO and waits for its reply. Dropping the link
    /// unsubscribes.
    pub async fn open(services: &'a [Service<'a>], limit: Duration) -> Result<Self> {
        let service = Uuid::from_u128(opo::SERVICE);
        let command_target = Target {
            service,
            characteristic: Uuid::from_u128(opo::COMMAND),
        };
        let command = select(services, command_target)?;
        check_write_mode(command, command_target, WriteMode::WithoutResponse)?;
        let response = select(
            services,
            Target {
                service,
                characteristic: Uuid::from_u128(opo::RESPONSE),
            },
        )?;
        // Subscribe before writing so no reply can be missed.
        let replies = bounded(limit, "subscribe", response.subscribe()).await?;
        let mut link = Self {
            command,
            replies,
            limit,
        };
        link.request(
            &opo::HELLO,
            opo::CATEGORY_SYSTEM,
            opo::COMMAND_REPLY,
            opo::HELLO_SEQUENCE,
            "HELLO",
        )
        .await?;
        Ok(link)
    }

    /// Sends `frame` once and waits for the reply with the given category, reply command
    /// and echoed sequence, skipping anything else. Returns the decoded and raw reply.
    pub async fn request(
        &mut self,
        frame: &[u8],
        category: u8,
        reply_command: u8,
        sequence: u8,
        what: &str,
    ) -> Result<(opo::Frame, Vec<u8>)> {
        write_once(self.command, frame, WriteMode::WithoutResponse, self.limit).await?;
        let deadline = Instant::now() + self.limit;
        loop {
            match timeout_at(deadline, self.replies.next()).await {
                Ok(Some(Ok(bytes))) => {
                    if let Ok(reply) = opo::Frame::decode(&bytes)
                        && reply.is_reply(category, reply_command, sequence)
                    {
                        return Ok((reply, bytes));
                    }
                }
                Ok(Some(Err(error))) => return Err(error),
                Ok(None) => {
                    return Err(Error::new(
                        ErrorKind::Disconnected,
                        format!("reply stream ended before the {what} reply"),
                    ));
                }
                Err(_) => {
                    return Err(Error::new(
                        ErrorKind::Timeout,
                        format!("no {what} reply within {}", format_duration(self.limit)),
                    ));
                }
            }
        }
    }
}

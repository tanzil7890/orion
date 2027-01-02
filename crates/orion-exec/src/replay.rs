//! A single sequence orders both data streams and the terminal exit.
//! Only acknowledged frames may be discarded before the replay deadline.
use crate::{
    limits::CHUNK,
    stream::{Event, ServerFrame, State},
};
use orion_errors::{Code, Result};
use std::collections::VecDeque;

#[cfg_attr(
    feature = "dev-replay",
    derive(Clone, serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "dev-replay", serde(deny_unknown_fields))]
pub(crate) struct Replay {
    frames: VecDeque<ServerFrame>,
    acknowledged: u32,
    sent: u32,
    window: usize,
}

impl Replay {
    pub fn new(window: usize) -> Self {
        let mut replay = Self {
            frames: VecDeque::new(),
            acknowledged: 0,
            sent: 0,
            window,
        };
        replay.push(
            0,
            Event::Status {
                state: State::Started,
            },
        );
        replay
    }

    pub fn push(&mut self, stream_id: u8, event: Event) {
        self.frames.push_back(ServerFrame {
            stream_id,
            sequence: self.acknowledged + self.frames.len() as u32 + 1,
            event,
        });
    }

    pub fn data(&mut self, stream_id: u8, mut text: &str) {
        while !text.is_empty() {
            let (chunk, rest) = text.split_at(text.floor_char_boundary(CHUNK));
            let data = chunk.to_owned();
            self.push(
                stream_id,
                if stream_id == 1 {
                    Event::Stdout { data }
                } else {
                    Event::Stderr { data }
                },
            );
            text = rest;
        }
    }

    pub fn acknowledge(&mut self, ack: u32, window: Option<usize>) -> Result<()> {
        if ack < self.acknowledged {
            return Err(Code::PreconditionFailed);
        }
        if ack > self.sent {
            return Err(Code::InvalidArgument);
        }
        self.frames.drain(..(ack - self.acknowledged) as usize);
        self.acknowledged = ack;
        if let Some(window) = window {
            self.window = window;
        }
        Ok(())
    }

    pub fn read(&mut self) -> Vec<ServerFrame> {
        let mut available = self.window;
        let mut out = Vec::new();
        for frame in &self.frames {
            if let Event::Stdout { data } | Event::Stderr { data } = &frame.event {
                let Some(left) = available.checked_sub(data.len()) else {
                    break;
                };
                available = left;
            }
            out.push(frame.clone());
            self.sent = self.sent.max(frame.sequence);
        }
        out
    }
}

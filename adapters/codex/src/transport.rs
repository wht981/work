//! Transport abstraction. The adapter never owns a process handle: the pool
//! (#26) injects a handle implementing this trait, and tests inject a
//! scripted in-memory double.
use crate::proto::{self, Message};

/// What the instance handle can report to the protocol layer.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Raw bytes from the service; may split or join frames.
    Bytes(Vec<u8>),
    /// The connection dropped; the instance may still be alive. Nothing is
    /// resumed or resent automatically.
    Disconnected,
    /// The process exited; this instance generation is fenced for good.
    Exited,
}

pub trait Transport {
    /// One call writes exactly one outbound frame.
    fn write(&mut self, frame: &[u8]);
    /// Drain pending inbound events.
    fn poll(&mut self) -> Vec<Event>;
}

/// Scripted in-memory double: the test enqueues frames (also delayed,
/// out-of-order or duplicated), disconnects and exits, and observes every
/// outbound frame.
#[derive(Default)]
pub struct Scripted {
    pub written: Vec<Vec<u8>>,
    inbox: std::collections::VecDeque<Event>,
}

impl Scripted {
    pub fn new() -> Self {
        Self::default()
    }
    /// Enqueue one whole encoded frame.
    pub fn feed(&mut self, message: &Message) {
        let mut bytes = proto::encode(message).into_bytes();
        bytes.push(b'\n');
        self.inbox.push_back(Event::Bytes(bytes));
    }
    /// Enqueue raw bytes, e.g. half a frame to simulate a split read.
    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.inbox.push_back(Event::Bytes(bytes.to_vec()));
    }
    pub fn disconnect(&mut self) {
        self.inbox.push_back(Event::Disconnected);
    }
    pub fn exited(&mut self) {
        self.inbox.push_back(Event::Exited);
    }
    /// Decode every outbound frame. Observation helper for assertions.
    pub fn written_messages(&self) -> Vec<Message> {
        self.written
            .iter()
            .map(|frame| {
                proto::decode(std::str::from_utf8(frame).expect("frame utf-8").trim_end())
                    .expect("outbound frame decodes")
            })
            .collect()
    }
    pub fn written_methods(&self) -> Vec<String> {
        self.written_messages()
            .iter()
            .filter_map(|m| m.method().map(str::to_string))
            .collect()
    }
}

impl Transport for Scripted {
    fn write(&mut self, frame: &[u8]) {
        self.written.push(frame.to_vec());
    }
    fn poll(&mut self) -> Vec<Event> {
        self.inbox.drain(..).collect()
    }
}

#[test]
fn scripted_records_each_frame_once() {
    let mut t = Scripted::new();
    t.write(b"{}\n");
    t.feed(&proto::initialize("req-1"));
    t.disconnect();
    let events = <Scripted as Transport>::poll(&mut t);
    assert_eq!(events.len(), 2);
    assert!(matches!(events[1], Event::Disconnected));
    assert!(<Scripted as Transport>::poll(&mut t).is_empty());
    assert_eq!(t.written, vec![b"{}\n".to_vec()]);
}

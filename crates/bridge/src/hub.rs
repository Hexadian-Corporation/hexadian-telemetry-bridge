//! Gives each connection the fields it asked for.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hexadian_telemetry_protocol::{BridgeMessage, limits};
use hexadian_telemetry_schema::{FieldPath, Frame};
use serde_json::Value;
use tokio::sync::Notify;

/// The discrete events, which must not be lost with a dropped frame.
const EVENTS: &str = "events.events";

struct Prepared {
    n: u64,
    received_at_ms: u64,
    dropped: u64,
    fields: BTreeMap<String, Value>,
}

#[derive(Default)]
struct Queue {
    paths: Vec<FieldPath>,
    prepared: u64,
    frames: VecDeque<Prepared>,
}

/// The frames waiting for one connection.
#[derive(Default)]
pub struct Outbox {
    queue: Mutex<Queue>,
    ready: Notify,
}

impl Outbox {
    /// Replaces the subscription and forgets the frames of the previous one.
    pub fn subscribe(&self, paths: Vec<FieldPath>) {
        let mut queue = lock(&self.queue);
        queue.paths = paths;
        queue.frames.clear();
    }

    /// Waits for the next frame.
    pub async fn next(&self) -> BridgeMessage {
        loop {
            let ready = self.ready.notified();
            if let Some(frame) = lock(&self.queue).frames.pop_front() {
                return BridgeMessage::Frame {
                    n: frame.n,
                    received_at_ms: frame.received_at_ms,
                    dropped: frame.dropped,
                    fields: frame.fields,
                };
            }
            ready.await;
        }
    }

    fn push(&self, frame: &Frame, received_at_ms: u64) {
        let mut queue = lock(&self.queue);
        if queue.paths.is_empty() {
            return;
        }
        let fields = queue
            .paths
            .iter()
            .filter_map(|path| Some((path.as_str().to_owned(), path.project(frame)?)))
            .collect();
        queue.prepared += 1;
        let n = queue.prepared;
        queue.frames.push_back(Prepared {
            n,
            received_at_ms,
            dropped: 0,
            fields,
        });
        if queue.frames.len() > limits::FRAME_QUEUE
            && let Some(dropped) = queue.frames.pop_front()
            && let Some(next) = queue.frames.front_mut()
        {
            next.dropped += dropped.dropped + 1;
            carry_events(dropped.fields, &mut next.fields);
        }
        drop(queue);
        self.ready.notify_one();
    }
}

fn carry_events(mut from: BTreeMap<String, Value>, to: &mut BTreeMap<String, Value>) {
    let Some(Value::Array(mut events)) = from.remove(EVENTS) else {
        return;
    };
    if let Some(Value::Array(newer)) = to.get_mut(EVENTS) {
        events.append(newer);
    }
    let excess = events.len().saturating_sub(limits::CARRIED_EVENTS);
    events.drain(..excess);
    to.insert(EVENTS.to_owned(), Value::Array(events));
}

/// Every authenticated connection.
#[derive(Default)]
pub struct Hub {
    outboxes: Mutex<HashMap<u64, Arc<Outbox>>>,
}

impl Hub {
    /// Adds a connection.
    pub fn join(&self, connection: u64) -> Arc<Outbox> {
        let outbox = Arc::<Outbox>::default();
        lock(&self.outboxes).insert(connection, Arc::clone(&outbox));
        outbox
    }

    /// Removes a connection.
    pub fn leave(&self, connection: u64) {
        lock(&self.outboxes).remove(&connection);
    }

    /// Gives a frame to every connection.
    pub fn publish(&self, frame: &Frame, received_at_ms: u64) {
        for outbox in lock(&self.outboxes).values() {
            outbox.push(frame, received_at_ms);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use sc_telemetry_proto::v1::{EventsFrame, FrameHeader, GameEvent, TelemetryStreamResponse};

    use super::*;

    fn frame(sequence: u64, events: usize) -> Frame {
        let frame = TelemetryStreamResponse {
            header: Some(FrameHeader {
                sequence,
                ..Default::default()
            }),
            events: Some(EventsFrame {
                events: vec![
                    GameEvent {
                        r#type: i32::try_from(sequence).expect("small") + 1000,
                    };
                    events
                ],
            }),
            ..Default::default()
        };
        Frame::decode(&frame.encode_to_vec()).expect("a frame")
    }

    fn paths(paths: &[&str]) -> Vec<FieldPath> {
        paths
            .iter()
            .map(|path| FieldPath::parse(path).expect("a path"))
            .collect()
    }

    async fn next(outbox: &Outbox) -> (u64, u64, BTreeMap<String, Value>) {
        match outbox.next().await {
            BridgeMessage::Frame {
                n, dropped, fields, ..
            } => (n, dropped, fields),
            _ => panic!("not a frame"),
        }
    }

    #[tokio::test]
    async fn each_connection_gets_only_its_paths_and_none_without_a_subscription() {
        let hub = Hub::default();
        let (one, two, silent) = (hub.join(1), hub.join(2), hub.join(3));
        one.subscribe(paths(&["header.sequence"]));
        two.subscribe(paths(&["events.events"]));
        hub.publish(&frame(5, 1), 9);
        assert_eq!(
            next(&one).await.2.keys().collect::<Vec<_>>(),
            ["header.sequence"]
        );
        assert_eq!(
            next(&two).await.2.keys().collect::<Vec<_>>(),
            ["events.events"]
        );
        assert!(lock(&silent.queue).frames.is_empty());

        hub.leave(1);
        hub.publish(&frame(6, 1), 9);
        assert!(lock(&one.queue).frames.is_empty());
    }

    #[tokio::test]
    async fn a_slow_page_loses_old_frames_but_not_their_events() {
        let hub = Hub::default();
        let outbox = hub.join(1);
        outbox.subscribe(paths(&["header.sequence", "events.events"]));
        let extra = 3;
        for sequence in 1..=(limits::FRAME_QUEUE as u64 + extra) {
            hub.publish(&frame(sequence, usize::from(sequence <= 2)), 0);
        }
        let (n, dropped, fields) = next(&outbox).await;
        assert_eq!((n, dropped), (extra + 1, extra));
        let events = fields[EVENTS].as_array().expect("a list");
        let types: Vec<_> = events.iter().map(|e| e["type"].clone()).collect();
        assert_eq!(types, [1001, 1002]);
        assert_eq!(next(&outbox).await.1, 0);
    }

    #[tokio::test]
    async fn carried_events_are_limited_to_the_newest() {
        let hub = Hub::default();
        let outbox = hub.join(1);
        outbox.subscribe(paths(&["events.events"]));
        for sequence in 1..=(limits::FRAME_QUEUE as u64 + 10) {
            hub.publish(&frame(sequence, 40), 0);
        }
        let events = next(&outbox).await.2.remove(EVENTS).expect("events");
        let events = events.as_array().expect("a list").clone();
        assert_eq!(events.len(), limits::CARRIED_EVENTS);
        assert_eq!(events.last().expect("one")["type"], 1011);
    }

    #[test]
    fn a_new_subscription_forgets_the_waiting_frames() {
        let hub = Hub::default();
        let outbox = hub.join(1);
        outbox.subscribe(paths(&["header.sequence"]));
        hub.publish(&frame(1, 0), 0);
        outbox.subscribe(paths(&["events.events"]));
        assert!(lock(&outbox.queue).frames.is_empty());
    }
}

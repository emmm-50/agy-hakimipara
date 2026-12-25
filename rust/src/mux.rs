// Adapted from LeisureLake/agy-hakimipara 3eb4c873 src/mux-queue.js (see LICENSE and NOTICE.md).
//! Per-session FIFO queue state, tail coalescing rules, and backpressure decisions.

use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaKey {
    pub turn: i64,
    pub step: i64,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    id: u64,
    delta: Option<DeltaKey>,
}

#[derive(Debug, Default)]
struct Lane {
    queue: VecDeque<Entry>,
    draining: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueResult {
    pub id: u64,
    pub start_drain: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DequeueResult {
    pub id: u64,
    pub should_resume: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishResult {
    pub dropped: Vec<u64>,
    pub should_resume: bool,
}

fn normalize_cap(max_backlog: f64) -> f64 {
    let value = if max_backlog.is_nan() || max_backlog == 0.0 {
        512.0
    } else {
        max_backlog
    };
    crate::js_round(value).max(16.0)
}

fn normalize_reserve(cap: f64, burst_reserve: f64) -> f64 {
    let floored = burst_reserve.floor();
    let value = if floored.is_nan() || floored == 0.0 {
        0.0
    } else {
        floored
    };
    value.max(0.0).min(128.0).min(cap)
}

fn coalesce_tail_id(cap: f64, lane: &Lane, incoming: DeltaKey) -> Option<u64> {
    if (lane.queue.len() as f64) < cap.min(8.0) {
        return None;
    }
    lane.queue
        .back()
        .filter(|tail| tail.delta == Some(incoming))
        .map(|tail| tail.id)
}

pub struct MuxQueueCore {
    cap: f64,
    reserve: f64,
    lanes: HashMap<u64, Lane>,
    pending: usize,
    waiting: bool,
    next_id: u64,
}

impl MuxQueueCore {
    pub fn new(max_backlog: f64, burst_reserve: f64) -> Self {
        let cap = normalize_cap(max_backlog);
        let reserve = normalize_reserve(cap, burst_reserve);
        Self {
            cap,
            reserve,
            lanes: HashMap::new(),
            pending: 0,
            waiting: false,
            next_id: 1,
        }
    }

    fn take_resume(&mut self) -> bool {
        if self.waiting && (self.pending as f64) <= self.cap * 2.0 {
            self.waiting = false;
            true
        } else {
            false
        }
    }

    pub fn should_wait(&mut self) -> bool {
        let pending = self.pending as f64;
        if pending < self.cap * 3.0 {
            return false;
        }
        if self.waiting {
            return true;
        }
        if pending < self.cap * 3.0 + self.reserve {
            let stalled = self.cap * 2.0;
            if self
                .lanes
                .values()
                .any(|lane| (lane.queue.len() as f64) >= stalled)
            {
                return false;
            }
        }
        self.waiting = true;
        true
    }

    pub fn coalesce_candidate(&self, lane_id: u64, delta: DeltaKey) -> Option<u64> {
        let lane = self.lanes.get(&lane_id)?;
        coalesce_tail_id(self.cap, lane, delta)
    }

    pub fn enqueue(
        &mut self,
        lane_id: u64,
        delta: Option<DeltaKey>,
        replace_id: Option<u64>,
    ) -> EnqueueResult {
        let lane = self.lanes.entry(lane_id).or_default();
        if let (Some(target_id), Some(incoming)) = (replace_id, delta) {
            if coalesce_tail_id(self.cap, lane, incoming) == Some(target_id) {
                return EnqueueResult {
                    id: target_id,
                    start_drain: false,
                };
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        lane.queue.push_back(Entry { id, delta });
        self.pending += 1;
        let start_drain = !lane.draining;
        lane.draining = true;
        EnqueueResult { id, start_drain }
    }

    pub fn dequeue(&mut self, lane_id: u64) -> Option<DequeueResult> {
        let lane = self.lanes.get_mut(&lane_id)?;
        let entry = lane.queue.pop_front()?;
        self.pending -= 1;
        Some(DequeueResult {
            id: entry.id,
            should_resume: self.take_resume(),
        })
    }

    pub fn finish_lane(&mut self, lane_id: u64) -> FinishResult {
        let Some(lane) = self.lanes.remove(&lane_id) else {
            return FinishResult {
                dropped: Vec::new(),
                should_resume: false,
            };
        };
        let dropped: Vec<u64> = lane.queue.into_iter().map(|entry| entry.id).collect();
        self.pending = self.pending.saturating_sub(dropped.len());
        FinishResult {
            dropped,
            should_resume: self.take_resume(),
        }
    }
}

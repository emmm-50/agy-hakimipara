// Adapted from LeisureLake/agy-hakimipara 3eb4c873 src/mux-queue.js (see LICENSE and NOTICE.md).
use hakimi_bm25::mux::{DeltaKey, MuxQueueCore};
use napi_derive::napi;

#[napi(object)]
pub struct EnqueueDecision {
    pub id: i64,
    pub start_drain: bool,
}

#[napi(object)]
pub struct DequeueItem {
    pub id: i64,
    pub should_resume: bool,
}

#[napi(object)]
pub struct FinishLaneResult {
    pub dropped: Vec<i64>,
    pub should_resume: bool,
}

#[napi]
pub struct MuxQueue {
    inner: MuxQueueCore,
}

#[napi]
impl MuxQueue {
    #[napi(constructor)]
    pub fn new(max_backlog: f64, burst_reserve: f64) -> Self {
        Self {
            inner: MuxQueueCore::new(max_backlog, burst_reserve),
        }
    }

    #[napi]
    pub fn should_wait(&mut self) -> bool {
        self.inner.should_wait()
    }

    #[napi]
    pub fn coalesce_candidate(&self, lane_id: i64, turn: i64, step: i64) -> Option<i64> {
        self.inner
            .coalesce_candidate(lane_id as u64, DeltaKey { turn, step })
            .map(|id| id as i64)
    }

    #[napi]
    pub fn enqueue(
        &mut self,
        lane_id: i64,
        turn: Option<i64>,
        step: Option<i64>,
        replace_id: Option<i64>,
    ) -> EnqueueDecision {
        let delta = turn.zip(step).map(|(turn, step)| DeltaKey { turn, step });
        let target = replace_id.filter(|&id| id > 0).map(|id| id as u64);
        let result = self.inner.enqueue(lane_id as u64, delta, target);
        EnqueueDecision {
            id: result.id as i64,
            start_drain: result.start_drain,
        }
    }

    #[napi]
    pub fn dequeue(&mut self, lane_id: i64) -> Option<DequeueItem> {
        self.inner.dequeue(lane_id as u64).map(|item| DequeueItem {
            id: item.id as i64,
            should_resume: item.should_resume,
        })
    }

    #[napi]
    pub fn finish_lane(&mut self, lane_id: i64) -> FinishLaneResult {
        let result = self.inner.finish_lane(lane_id as u64);
        FinishLaneResult {
            dropped: result.dropped.into_iter().map(|id| id as i64).collect(),
            should_resume: result.should_resume,
        }
    }
}

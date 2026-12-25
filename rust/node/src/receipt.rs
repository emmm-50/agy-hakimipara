use hakimi_bm25::receipt;
use napi_derive::napi;

#[napi(object)]
pub struct ModelMessagesInput {
    pub recent_seqs: Vec<f64>,
    pub shown_context_seqs: Vec<f64>,
    pub message_seqs: Vec<f64>,
    pub quoted_recent_seqs: Vec<f64>,
    pub unread_seqs: Vec<f64>,
    pub model_seen_seqs: Vec<f64>,
    pub last_unread_seq: f64,
    pub last_read_through_seq: f64,
}

#[napi(object)]
pub struct ModelMessagesOutput {
    pub shown_context_seqs: Vec<f64>,
    pub model_seen_seqs: Vec<f64>,
    pub read_through_seq: f64,
}

#[napi(object)]
pub struct AcknowledgeOutput {
    pub keep_indices: Vec<u32>,
    pub last_read_through_seq: f64,
    pub removed_count: u32,
}

#[napi]
pub fn read_through_seq(
    model_seen_seqs: Vec<f64>,
    additional_seqs: Vec<f64>,
    unread_seqs: Vec<f64>,
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> f64 {
    receipt::read_through_seq(
        &model_seen_seqs,
        &additional_seqs,
        &unread_seqs,
        last_unread_seq,
        last_read_through_seq,
    ) as f64
}

#[napi]
pub fn note_model_messages(input: ModelMessagesInput) -> ModelMessagesOutput {
    let output = receipt::note_model_messages(receipt::ModelMessagesInput {
        recent_seqs: &input.recent_seqs,
        shown_context_seqs: &input.shown_context_seqs,
        message_seqs: &input.message_seqs,
        quoted_recent_seqs: &input.quoted_recent_seqs,
        unread_seqs: &input.unread_seqs,
        model_seen_seqs: &input.model_seen_seqs,
        last_unread_seq: input.last_unread_seq,
        last_read_through_seq: input.last_read_through_seq,
    });
    ModelMessagesOutput {
        shown_context_seqs: output
            .shown_context_seqs
            .into_iter()
            .map(|seq| seq as f64)
            .collect(),
        model_seen_seqs: output
            .model_seen_seqs
            .into_iter()
            .map(|seq| seq as f64)
            .collect(),
        read_through_seq: output.read_through_seq as f64,
    }
}

#[napi]
pub fn is_valid_read_through_seq(
    seq: f64,
    is_agent: bool,
    model_seen_seqs: Vec<f64>,
    unread_seqs: Vec<f64>,
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> bool {
    receipt::requested_read_through_seq(
        seq,
        is_agent,
        &model_seen_seqs,
        &unread_seqs,
        last_unread_seq,
        last_read_through_seq,
    )
    .is_some()
}

#[napi]
pub fn acknowledge_messages(
    unread_seqs: Vec<f64>,
    clear_all: bool,
    through_seq: f64,
    last_unread_seq: f64,
    last_read_through_seq: f64,
) -> AcknowledgeOutput {
    let output = receipt::acknowledge_messages(
        &unread_seqs,
        (!clear_all).then_some(through_seq),
        last_unread_seq,
        last_read_through_seq,
    );
    AcknowledgeOutput {
        keep_indices: output.keep_indices,
        last_read_through_seq: output.last_read_through_seq as f64,
        removed_count: output.removed_count,
    }
}

use hakimi_bm25::turn::TurnCollector;
use napi_derive::napi;

#[napi(object)]
pub struct TurnEnd {
    pub text_units: Vec<u32>,
    pub final_text_units: Vec<u32>,
}

#[napi]
pub struct NativeTurnCollector {
    inner: TurnCollector,
}

#[napi]
impl NativeTurnCollector {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            inner: TurnCollector::new(),
        }
    }

    #[napi]
    pub fn start(&mut self, turn_id: u32) {
        self.inner.start(turn_id);
    }

    #[napi]
    pub fn on_tool(&mut self, turn_id: u32) {
        self.inner.on_tool(turn_id);
    }

    #[napi]
    pub fn on_message(&mut self, turn_id: u32, text_units: Vec<u32>, has_non_whitespace: bool) {
        let units: Vec<u16> = text_units.into_iter().map(|u| u as u16).collect();
        self.inner.on_message(turn_id, &units, has_non_whitespace);
    }

    #[napi]
    pub fn end(&mut self, turn_id: u32) -> Option<TurnEnd> {
        self.inner.end(turn_id).map(|turn| TurnEnd {
            text_units: turn.text.into_iter().map(u32::from).collect(),
            final_text_units: turn.final_text.into_iter().map(u32::from).collect(),
        })
    }

    #[napi]
    pub fn has(&self, turn_id: u32) -> bool {
        self.inner.has(turn_id)
    }

    #[napi]
    pub fn size(&self) -> u32 {
        self.inner.size() as u32
    }
}

use serde::{Deserialize, Serialize};

pub type TabId = u32;
pub type SlotId = u8;

#[repr(C)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FrameMeta {
    pub tab_id: TabId,
    pub slot_id: SlotId,
    pub _pad: [u8; 3],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub data_ptr: usize,
    pub data_len: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Navigate { tab_id: TabId, url: String },
    Resize { tab_id: TabId, width: u32, height: u32 },
    Scroll { tab_id: TabId, dx: f32, dy: f32 },
    TextInput { tab_id: TabId, text: String },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    FrameReady(FrameMeta),
    TitleChanged { tab_id: TabId, title: String },
    UrlChanged { tab_id: TabId, url: String },
    Error { tab_id: Option<TabId>, message: String },
}

mod servo_backend;

use std::collections::VecDeque;
use std::os::raw::{c_char, c_int};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use tgb_core::{Command, Event, FrameMeta, SlotId, TabId};

struct DoubleBuffer {
    slots: [Vec<u8>; 2],
    width: u32,
    height: u32,
    ready_slot: Option<SlotId>,
    busy_slot: Option<SlotId>,
}

impl DoubleBuffer {
    fn new(width: u32, height: u32) -> Self {
        let size = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        Self {
            slots: [vec![0u8; size], vec![0u8; size]],
            width,
            height,
            ready_slot: None,
            busy_slot: None,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        let size = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        self.width = width;
        self.height = height;
        self.slots[0].resize(size, 0);
        self.slots[1].resize(size, 0);
        self.ready_slot = None;
        self.busy_slot = None;
    }

    fn pick_back_slot(&self) -> SlotId {
        let candidate: SlotId = match self.ready_slot {
            Some(0) => 1,
            Some(1) => 0,
            _ => 0,
        };
        if self.busy_slot == Some(candidate) {
            if candidate == 0 { 1 } else { 0 }
        } else {
            candidate
        }
    }

    fn publish_rgba<F>(&mut self, tab_id: TabId, fill: F) -> Result<FrameMeta, String>
    where
        F: FnOnce(u32, u32, &mut [u8]) -> Result<(), String>,
    {
        let idx = self.pick_back_slot() as usize;
        let w = self.width;
        let h = self.height;
        fill(w, h, &mut self.slots[idx][..])?;
        self.ready_slot = Some(idx as SlotId);
        let stride = w.saturating_mul(4);
        Ok(FrameMeta {
            tab_id,
            slot_id: idx as SlotId,
            _pad: [0; 3],
            width: w,
            height: h,
            stride,
            data_ptr: self.slots[idx].as_ptr() as usize,
            data_len: self.slots[idx].len(),
        })
    }

    fn publish_stub_pattern(&mut self, tab_id: TabId, tick: u8) -> FrameMeta {
        self.publish_rgba(tab_id, |w, h, dst| {
            let stride = (w as usize).saturating_mul(4);
            for y in 0..h {
                for x in 0..w {
                    let off = (y as usize) * stride + (x as usize) * 4;
                    if off + 3 < dst.len() {
                        dst[off] = ((x & 0xff) as u8).wrapping_add(tick);
                        dst[off + 1] = ((y & 0xff) as u8).wrapping_add(tick.wrapping_mul(2));
                        dst[off + 2] = 128u8.wrapping_add(tick);
                        dst[off + 3] = 255;
                    }
                }
            }
            Ok(())
        })
        .unwrap()
    }

    fn acquire_ready(&mut self, tab_id: TabId) -> Option<FrameMeta> {
        let slot = self.ready_slot?;
        self.busy_slot = Some(slot);
        let idx = slot as usize;
        Some(FrameMeta {
            tab_id,
            slot_id: slot,
            _pad: [0; 3],
            width: self.width,
            height: self.height,
            stride: self.width.saturating_mul(4),
            data_ptr: self.slots[idx].as_ptr() as usize,
            data_len: self.slots[idx].len(),
        })
    }

    fn release_slot(&mut self, slot_id: SlotId) {
        if self.busy_slot == Some(slot_id) {
            self.busy_slot = None;
        }
    }
}

struct SharedState {
    cmds: VecDeque<Command>,
    events: VecDeque<Event>,
    buf: DoubleBuffer,
    tick: u8,
}

pub struct TgbEngine {
    efd: c_int,
    running: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
    worker: Option<JoinHandle<()>>,
}

impl TgbEngine {
    fn signal(&self) {
        let val: u64 = 1;
        unsafe {
            let _ = libc::write(
                self.efd,
                &val as *const u64 as *const libc::c_void,
                std::mem::size_of::<u64>(),
            );
        }
    }

    fn push_event(&self, ev: Event) {
        if let Ok(mut st) = self.state.lock() {
            st.events.push_back(ev);
        }
        self.signal();
    }
}

impl Drop for TgbEngine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.signal();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        unsafe {
            if self.efd >= 0 {
                libc::close(self.efd);
            }
        }
    }
}

fn emit_frame_for_tab(
    state: &Arc<Mutex<SharedState>>,
    efd: c_int,
    tab_id: TabId,
    #[cfg(feature = "real-servo")] bridge: &mut servo_backend::RealServoFrameBridge,
) {
    #[cfg(feature = "real-servo")]
    let res = {
        let mut s = state.lock().unwrap();
        let meta_res = s.buf.publish_rgba(tab_id, |w, h, dst| {
            bridge.render_frame_rgba(w, h, dst)
        });
        match meta_res {
            Ok(meta) => {
                s.events.push_back(Event::FrameReady(meta));
                Ok(())
            }
            Err(msg) => {
                s.events.push_back(Event::Error {
                    tab_id: Some(tab_id),
                    message: msg,
                });
                Err(())
            }
        }
    };

    #[cfg(not(feature = "real-servo"))]
    let res: Result<(), ()> = {
        let mut s = state.lock().unwrap();
        s.tick = s.tick.wrapping_add(16);
        let t = s.tick;
        let meta = s.buf.publish_stub_pattern(tab_id, t);
        s.events.push_back(Event::FrameReady(meta));
        Ok(())
    };

    if res.is_ok() {
        let val: u64 = 1;
        unsafe {
            let _ = libc::write(
                efd,
                &val as *const u64 as *const libc::c_void,
                std::mem::size_of::<u64>(),
            );
        }
    }
}

#[no_mangle]
pub extern "C" fn tgb_engine_new(width: u32, height: u32) -> *mut TgbEngine {
    let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if efd < 0 {
        return std::ptr::null_mut();
    }

    let w_init = width.max(1);
    let h_init = height.max(1);
    let running = Arc::new(AtomicBool::new(true));
    let state = Arc::new(Mutex::new(SharedState {
        cmds: VecDeque::new(),
        events: VecDeque::new(),
        buf: DoubleBuffer::new(w_init, h_init),
        tick: 0,
    }));

    let run_c = Arc::clone(&running);
    let st_c = Arc::clone(&state);

    let worker = thread::spawn(move || {
        #[cfg(feature = "real-servo")]
        let mut bridge = match servo_backend::RealServoFrameBridge::new(w_init, h_init) {
            Ok(b) => b,
            Err(err) => {
                if let Ok(mut s) = st_c.lock() {
                    s.events.push_back(Event::Error {
                        tab_id: None,
                        message: err,
                    });
                }
                return;
            }
        };

        while run_c.load(Ordering::SeqCst) {
            let next_cmd = st_c.lock().ok().and_then(|mut s| s.cmds.pop_front());
            match next_cmd {
                Some(Command::Navigate { tab_id, url }) => {
                    #[cfg(feature = "real-servo")]
                    bridge.navigate(&url);

                    if let Ok(mut s) = st_c.lock() {
                        s.events.push_back(Event::UrlChanged { tab_id, url });
                    }
                    emit_frame_for_tab(
                        &st_c,
                        efd,
                        tab_id,
                        #[cfg(feature = "real-servo")]
                        &mut bridge,
                    );
                }
                Some(Command::Resize { tab_id, width, height }) => {
                    let nw = width.max(1);
                    let nh = height.max(1);
                    #[cfg(feature = "real-servo")]
                    bridge.resize(nw, nh);
                    if let Ok(mut s) = st_c.lock() {
                        s.buf.resize(nw, nh);
                    }
                    emit_frame_for_tab(
                        &st_c,
                        efd,
                        tab_id,
                        #[cfg(feature = "real-servo")]
                        &mut bridge,
                    );
                }
                Some(Command::Scroll { tab_id, dx, dy }) => {
                    #[cfg(feature = "real-servo")]
                    bridge.scroll(dx, dy);
                    let _ = (dx, dy);
                    emit_frame_for_tab(
                        &st_c,
                        efd,
                        tab_id,
                        #[cfg(feature = "real-servo")]
                        &mut bridge,
                    );
                }
                Some(Command::TextInput { tab_id, text }) => {
                    #[cfg(feature = "real-servo")]
                    bridge.text_input(&text);
                    let _ = (tab_id, text);
                }
                Some(Command::Shutdown) => {
                    run_c.store(false, Ordering::SeqCst);
                    break;
                }
                None => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
    });

    let engine = Box::new(TgbEngine {
        efd,
        running,
        state,
        worker: Some(worker),
    });
    Box::into_raw(engine)
}

#[no_mangle]
pub extern "C" fn tgb_engine_destroy(ptr: *mut TgbEngine) {
    if ptr.is_null() {
        return;
    }
    unsafe {
        let _ = Box::from_raw(ptr);
    }
}

#[no_mangle]
pub extern "C" fn tgb_engine_event_fd(ptr: *const TgbEngine) -> c_int {
    if ptr.is_null() {
        return -1;
    }
    unsafe { (*ptr).efd }
}

#[no_mangle]
pub extern "C" fn tgb_engine_send_cmd(
    ptr: *mut TgbEngine,
    json_ptr: *const c_char,
    json_len: usize,
) -> c_int {
    if ptr.is_null() || json_ptr.is_null() {
        return -1;
    }
    let eng = unsafe { &*ptr };
    let bytes = unsafe { slice::from_raw_parts(json_ptr as *const u8, json_len) };
    let Ok(s) = std::str::from_utf8(bytes) else {
        eng.push_event(Event::Error {
            tab_id: None,
            message: "Invalid UTF-8 in command JSON".into(),
        });
        return -2;
    };
    let Ok(cmd) = serde_json::from_str::<Command>(s) else {
        eng.push_event(Event::Error {
            tab_id: None,
            message: "Invalid Command JSON schema".into(),
        });
        return -3;
    };

    if let Ok(mut st) = eng.state.lock() {
        st.cmds.push_back(cmd);
    }
    0
}

#[no_mangle]
pub extern "C" fn tgb_engine_poll_event(
    ptr: *mut TgbEngine,
    out_buf: *mut u8,
    out_cap: usize,
) -> isize {
    if ptr.is_null() || out_buf.is_null() || out_cap == 0 {
        return -1;
    }
    let eng = unsafe { &*ptr };
    let mut st = match eng.state.lock() {
        Ok(g) => g,
        Err(_) => return -1,
    };

    let Some(ev) = st.events.front() else {
        return 0;
    };
    let Ok(encoded) = serde_json::to_vec(ev) else {
        st.events.pop_front();
        return 0;
    };
    if encoded.len() > out_cap {
        return -1;
    }
    st.events.pop_front();
    unsafe {
        std::ptr::copy_nonoverlapping(encoded.as_ptr(), out_buf, encoded.len());
    }
    encoded.len() as isize
}

#[no_mangle]
pub extern "C" fn tgb_engine_acquire_frame(
    ptr: *mut TgbEngine,
    tab_id: TabId,
    out_meta: *mut FrameMeta,
) -> c_int {
    if ptr.is_null() || out_meta.is_null() {
        return -1;
    }
    let eng = unsafe { &*ptr };
    let Ok(mut st) = eng.state.lock() else {
        return -1;
    };
    match st.buf.acquire_ready(tab_id) {
        Some(m) => {
            unsafe { *out_meta = m };
            0
        }
        None => 1,
    }
}

#[no_mangle]
pub extern "C" fn tgb_engine_release_frame(ptr: *mut TgbEngine, slot_id: SlotId) {
    if ptr.is_null() {
        return;
    }
    let eng = unsafe { &*ptr };
    if let Ok(mut st) = eng.state.lock() {
        st.buf.release_slot(slot_id);
    }
}

#[no_mangle]
pub extern "C" fn tgb_engine_drain_eventfd(fd: c_int) {
    if fd < 0 {
        return;
    }
    let mut buf = [0u8; 8];
    unsafe {
        let _ = libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, 8);
    }
}

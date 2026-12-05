//! wlrun – اجراکنندهٔ مینیمال و پرسرعت تک‌برنامه Wayland + XWayland خودکار در ترمینال
//! پشتیبانی از Octant (2x4) و Sextant (2x3)، کرسر بومی، Subsurface (Firefox/GTK/Qt) و ورودی چندزبانه

mod drawer;
mod input;
mod render;

use drawer::{current_clock_minute, map_ascii_to_lang, parse_calendar_kind, scan_graphical_apps_dwc, CalendarKind, DrawerAction, DrawerState, ExitAction, ExitDialogState, TextEngine};
use input::{parse_second_lang, SecondLang};
use render::*;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::{fd::{AsRawFd, OwnedFd}, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_output,
    delegate_seat, delegate_shm, delegate_viewporter, delegate_xdg_decoration, delegate_xdg_shell,
    input::{pointer::CursorImageStatus, Seat, SeatHandler, SeatState},
    output::{Mode as OutMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, Mode as PollMode, PostAction},
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode,
            shell::server::xdg_toplevel,
        },
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason, ObjectId},
            protocol::{
                wl_buffer, wl_callback::WlCallback, wl_output::WlOutput, wl_seat,
                wl_shm::Format as ShmFormat, wl_surface::WlSurface,
            },
            Client, Display, DisplayHandle, Resource,
        },
    },
    utils::{Serial, Transform, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            with_states, with_surface_tree_downward, BufferAssignment, CompositorClientState,
            CompositorHandler, CompositorState, Damage, SubsurfaceCachedState, SurfaceAttributes,
            TraversalAction,
        },
        cursor_shape::CursorShapeManagerState,
        output::{OutputHandler, OutputManagerState},
        selection::{
            data_device::{
                request_data_device_client_selection, set_data_device_focus,
                set_data_device_selection, ClientDndGrabHandler, DataDeviceHandler,
                DataDeviceState, ServerDndGrabHandler,
            },
            SelectionHandler, SelectionSource, SelectionTarget,
        },
        shell::xdg::{
            decoration::{XdgDecorationHandler, XdgDecorationState},
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
        },
        shm::{with_buffer_contents, ShmHandler, ShmState},
        socket::ListeningSocketSource,
        tablet_manager::TabletSeatHandler,
        viewporter::ViewporterState,
    },
};

pub static QUIT: AtomicBool = AtomicBool::new(false);
static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    QUIT.store(true, Ordering::SeqCst);
}

extern "C" fn on_winch(_: i32) {
    RESIZED.store(true, Ordering::SeqCst);
}

fn term_size() -> (i32, i32) {
    for fd in [1, 0, 2] {
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            if libc::ioctl(fd, libc::TIOCGWINSZ as libc::Ioctl, &mut ws) == 0
                && ws.ws_col > 0
                && ws.ws_row > 0
            {
                return (ws.ws_col as i32, ws.ws_row as i32);
            }
        }
    }
    if let Ok(tty) = std::fs::File::open("/dev/tty") {
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            if libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ as libc::Ioctl, &mut ws) == 0
                && ws.ws_col > 0
                && ws.ws_row > 0
            {
                return (ws.ws_col as i32, ws.ws_row as i32);
            }
        }
    }
    (80, 24)
}

struct TermGuard {
    saved: libc::termios,
    active: bool,
}

impl TermGuard {
    fn enter() -> Self {
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        unsafe {
            libc::tcgetattr(0, &mut saved);
            let mut t = saved;
            t.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ISIG | libc::IEXTEN);
            t.c_iflag &= !(libc::ICRNL | libc::INLCR | libc::IXON);
            t.c_cc[libc::VMIN] = 1;
            t.c_cc[libc::VTIME] = 0;
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
        print!("\x1B[?1049h\x1B[?25l\x1B[?7l\x1B[?1000h\x1B[?1003h\x1B[?1006h");
        let _ = std::io::stdout().flush();
        Self { saved, active: true }
    }
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                libc::tcsetattr(0, libc::TCSANOW, &self.saved);
            }
            print!("\x1B[?1006l\x1B[?1003l\x1B[?1000l\x1B[0m\x1B[?7h\x1B[?25h\x1B[?1049l");
            let _ = std::io::stdout().flush();
            self.active = false;
        }
    }
}

#[derive(Default)]
struct ClientState {
    compositor: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

enum ClipboardMsg {
    FromClient(String),
    FromSystem(String),
}

pub struct Tex {
    pub w: i32,
    pub h: i32,
    pub stride: i32,
    pub has_alpha: bool,
    pub bscale: i32,
    pub data: Vec<u8>,
}

pub struct WlRun {
    dh: DisplayHandle,
    compositor_state: CompositorState,
    shm_state: ShmState,
    xdg_state: XdgShellState,
    seat_state: SeatState<WlRun>,
    data_device_state: DataDeviceState,
    clipboard_text: Option<String>,
    pending_selection: Option<(Seat<WlRun>, String)>,
    clipboard_tx: Sender<ClipboardMsg>,
    clipboard_rx: Receiver<ClipboardMsg>,
    sys_push_tx: Sender<String>,
    #[allow(dead_code)]
    viewporter_state: ViewporterState,
    #[allow(dead_code)]
    output_manager_state: OutputManagerState,
    #[allow(dead_code)]
    xdg_decoration_state: XdgDecorationState,
    #[allow(dead_code)]
    cursor_shape_state: CursorShapeManagerState,
    seat: Seat<WlRun>,
    output: Output,

    toplevels: Vec<ToplevelSurface>,
    popups: Vec<PopupSurface>,
    xwayland_id: Option<ObjectId>,
    tex: HashMap<ObjectId, Tex>,
    frame_cbs: Vec<WlCallback>,

    w: i32,
    h: i32,
    scale: i32,
    active_src_w: i32,
    active_src_h: i32,
    frame: Vec<u8>,
    has_presented: bool,
    dirty: bool,

    t0: Instant,
    mouse: Option<(i32, i32)>,
    mouse_button: Option<u32>,
    esc_pending_at: Option<Instant>,
    pending_button_release: Option<(u32, Instant)>,
    cursor_kind: u8, // 0 = arrow, 1 = ibeam, 2 = hidden
    utf8_buf: Vec<u8>,
    pending_releases: Vec<(u32, Instant)>,
    hold_ms: u64,

    second_lang: Option<SecondLang>,
    lang_active: bool,
    is_terminal_app: bool,

    render_mode: RenderMode,
    backend: ColorBackend,
    exact_mode: bool,
    last_fg: ActiveColor,
    last_bg: ActiveColor,
    last_cells: Vec<[u64; 4]>,
    out_buf: Vec<u8>,
    band_bufs: Vec<Vec<u8>>,
    render_pool: RenderPool,
    stdout_writer: StdoutWriter,
    row_hashes: Vec<u64>,
    new_row_hashes: Vec<u64>,
    prev_cursor: Option<(i32, i32, u8, i32)>,
    damage_y0: i32,
    damage_y1: i32,
    damage_full: bool,
    full_redraw: bool,

    drawer: DrawerState,
    exit_dialog: ExitDialogState,
    text_engine: Option<TextEngine>,
    calendar: CalendarKind,
    drawer_only_mode: bool,
    launched_children: Vec<Child>,
    sock_name: String,
    rt_dir: String,
    x11_display: Option<String>,
    force_x11: bool,
    eff_log: String,
}

impl WlRun {
    pub fn active_surface(&self) -> Option<WlSurface> {
        if let Some(t) = self
            .toplevels
            .iter()
            .rev()
            .find(|t| self.xwayland_id.as_ref() != Some(&t.wl_surface().id()))
        {
            return Some(t.wl_surface().clone());
        }
        self.toplevels.last().map(|t| t.wl_surface().clone())
    }

    fn configure_all(&mut self) {
        let lw = (self.w / self.scale).max(16);
        let lh = (self.h / self.scale).max(16);
        for t in &self.toplevels {
            t.with_pending_state(|s| {
                s.size = Some((lw, lh).into());
                s.bounds = Some((lw, lh).into());
                s.states.set(xdg_toplevel::State::Activated);
                s.states.set(xdg_toplevel::State::Maximized);
            });
            t.send_configure();
        }
    }

    fn sync_focus(&mut self) {
        let target = self.active_surface();
        if let Some(kb) = self.seat.get_keyboard() {
            kb.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn real_window_count(&self) -> usize {
        self.toplevels
            .iter()
            .filter(|t| self.xwayland_id.as_ref() != Some(&t.wl_surface().id()))
            .count()
    }

    pub fn has_real_windows(&self) -> bool {
        self.real_window_count() > 0
    }

    pub fn active_is_terminal(&self) -> bool {
        if let Some(surf) = self.active_surface() {
            let app_id = with_states(&surf, |states| {
                states
                    .data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|d| d.lock().ok())
                    .and_then(|g| g.app_id.clone())
            });
            if let Some(id) = app_id {
                if !id.trim().is_empty() {
                    return is_terminal_cmd(id.trim());
                }
            }
        }
        self.is_terminal_app
    }

    pub fn open_exit_dialog(&mut self) {
        self.exit_dialog.open_dialog();
        self.damage_full = true;
        self.full_redraw = true;
        self.dirty = true;
    }

    pub fn exit_dialog_move(&mut self, delta: isize) {
        self.exit_dialog.move_sel(delta);
        self.dirty = true;
    }

    pub fn exit_dialog_escape(&mut self) {
        self.exit_dialog.close_dialog();
        self.damage_full = true;
        self.full_redraw = true;
        self.dirty = true;
    }

    pub fn exit_dialog_activate(&mut self) {
        match self.exit_dialog.activate() {
            ExitAction::None => {}
            ExitAction::Redraw => {
                self.dirty = true;
            }
            ExitAction::Cancel => {
                self.damage_full = true;
                self.full_redraw = true;
                self.dirty = true;
            }
            ExitAction::ConfirmExit => {
                QUIT.store(true, Ordering::SeqCst);
            }
            ExitAction::Reboot => {
                let _ = Command::new("sh")
                    .args(["-c", "reboot 2>/dev/null || systemctl reboot 2>/dev/null || true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                QUIT.store(true, Ordering::SeqCst);
            }
            ExitAction::PowerOff => {
                let _ = Command::new("sh")
                    .args(["-c", "poweroff 2>/dev/null || systemctl poweroff 2>/dev/null || true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                QUIT.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn exit_dialog_mouse_event(&mut self, b: u32, col: i32, row: i32, release: bool) {
        let ch = self.render_mode.cell_h();
        let px = ((col - 1) * 2 + 1).clamp(0, self.w - 1);
        let py = ((row - 1) * ch + ch / 2).clamp(0, self.h - 1);
        match self.exit_dialog.handle_mouse_px(b, px, py, release) {
            ExitAction::None => {}
            ExitAction::Redraw => {
                self.dirty = true;
            }
            ExitAction::Cancel => {
                self.damage_full = true;
                self.full_redraw = true;
                self.dirty = true;
            }
            ExitAction::ConfirmExit => {
                QUIT.store(true, Ordering::SeqCst);
            }
            ExitAction::Reboot => {
                let _ = Command::new("sh")
                    .args(["-c", "reboot 2>/dev/null || systemctl reboot 2>/dev/null || true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                QUIT.store(true, Ordering::SeqCst);
            }
            ExitAction::PowerOff => {
                let _ = Command::new("sh")
                    .args(["-c", "poweroff 2>/dev/null || systemctl poweroff 2>/dev/null || true"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                QUIT.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn toggle_drawer(&mut self) {
        if self.drawer.open {
            if self.has_real_windows() {
                self.drawer.close_drawer();
                self.damage_full = true;
                self.full_redraw = true;
                self.dirty = true;
            }
        } else {
            self.drawer.open_drawer(self.second_lang);
            self.dirty = true;
        }
    }

    pub fn drawer_escape(&mut self) {
        if self.has_real_windows() {
            self.drawer.close_drawer();
            self.damage_full = true;
            self.full_redraw = true;
            self.dirty = true;
        } else if !self.drawer.query.is_empty() {
            self.drawer.clear_query(self.second_lang);
            self.dirty = true;
        }
    }

    pub fn drawer_move(&mut self, delta: isize) {
        self.drawer.move_sel(delta);
        self.dirty = true;
    }

    pub fn drawer_backspace(&mut self) {
        self.drawer.backspace(self.second_lang);
        self.dirty = true;
    }

    pub fn drawer_clear(&mut self) {
        self.drawer.clear_query(self.second_lang);
        self.dirty = true;
    }

    pub fn drawer_del_word(&mut self) {
        self.drawer.delete_word(self.second_lang);
        self.dirty = true;
    }

    pub fn drawer_push_char(&mut self, ch: char) {
        self.drawer.push_char(ch, self.second_lang);
        self.dirty = true;
    }

    pub fn drawer_ascii_char(&mut self, b: u8) {
        if self.lang_active {
            if let Some(lang) = self.second_lang {
                if let Some(ch) = map_ascii_to_lang(b, lang) {
                    self.drawer.push_char(ch, self.second_lang);
                    self.dirty = true;
                    return;
                }
            }
        }
        self.drawer.push_char(b as char, self.second_lang);
        self.dirty = true;
    }

    pub fn drawer_activate(&mut self) {
        if let Some(argv) = self.drawer.activate_selected() {
            self.drawer.close_drawer();
            if self.spawn_app(&argv).is_err() && !self.has_real_windows() {
                self.drawer.open_drawer(self.second_lang);
            }
            self.damage_full = true;
            self.full_redraw = true;
            self.dirty = true;
        }
    }

    pub fn drawer_mouse_event(&mut self, b: u32, col: i32, row: i32, release: bool) {
        let ch = self.render_mode.cell_h();
        let px = ((col - 1) * 2 + 1).clamp(0, self.w - 1);
        let py = ((row - 1) * ch + ch / 2).clamp(0, self.h - 1);
        let has_win = self.has_real_windows();
        match self.drawer.handle_mouse_px(b, px, py, release, has_win) {
            DrawerAction::None => {}
            DrawerAction::Redraw => {
                self.dirty = true;
            }
            DrawerAction::Close => {
                self.damage_full = true;
                self.full_redraw = true;
                self.dirty = true;
            }
            DrawerAction::Launch(argv) => {
                if self.spawn_app(&argv).is_err() && !self.has_real_windows() {
                    self.drawer.open_drawer(self.second_lang);
                }
                self.damage_full = true;
                self.full_redraw = true;
                self.dirty = true;
            }
        }
    }

    pub fn cycle_window(&mut self, next: bool) {
        let real_idxs: Vec<usize> = self
            .toplevels
            .iter()
            .enumerate()
            .filter(|(_, t)| self.xwayland_id.as_ref() != Some(&t.wl_surface().id()))
            .map(|(i, _)| i)
            .collect();
        if real_idxs.len() < 2 {
            return;
        }
        if next {
            let item = self.toplevels.remove(real_idxs[0]);
            self.toplevels.push(item);
        } else {
            let last_i = *real_idxs.last().unwrap();
            let item = self.toplevels.remove(last_i);
            self.toplevels.insert(real_idxs[0], item);
        }
        if self.drawer.open {
            self.drawer.close_drawer();
        }
        self.configure_all();
        self.sync_focus();
        self.damage_full = true;
        self.full_redraw = true;
        self.dirty = true;
    }

    pub fn close_active_window(&mut self) {
        if let Some(t) = self
            .toplevels
            .iter()
            .rev()
            .find(|t| self.xwayland_id.as_ref() != Some(&t.wl_surface().id()))
        {
            t.send_close();
            let _ = self.dh.flush_clients();
        }
    }

    pub fn spawn_app(&mut self, argv: &[String]) -> std::io::Result<()> {
        if argv.is_empty() {
            return Ok(());
        }
        let log_stdio = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.eff_log)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null());

        let mut cmd = Command::new(&argv[0]);
        if argv.len() > 1 {
            cmd.args(&argv[1..]);
        }
        cmd.env("WAYLAND_DISPLAY", &self.sock_name)
            .env("XDG_RUNTIME_DIR", &self.rt_dir)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe")
            .env("GALLIUM_DRIVER", "llvmpipe")
            .env("EGL_PLATFORM", "wayland")
            .env("SDL_RENDER_DRIVER", "software")
            .env("GSK_RENDERER", "cairo")
            .env("MOZ_WEBRENDER", "0")
            .env("MOZ_ACCELERATED", "0")
            .env("MOZ_DISABLE_CONTENT_SANDBOX", "1")
            .env("MOZ_DISABLE_RDD_SANDBOX", "1")
            .env("_JAVA_AWT_WM_NONREPARENTING", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log_stdio);

        if let Some(ref disp) = self.x11_display {
            cmd.env("DISPLAY", disp);
        } else {
            cmd.env_remove("DISPLAY");
        }

        if self.force_x11 && self.x11_display.is_some() {
            cmd.env("SDL_VIDEODRIVER", "x11")
                .env("GDK_BACKEND", "x11")
                .env("QT_QPA_PLATFORM", "xcb")
                .env("OZONE_PLATFORM", "x11")
                .env("WINIT_UNIX_BACKEND", "x11");
        } else {
            cmd.env("SDL_VIDEODRIVER", "wayland")
                .env("GDK_BACKEND", "wayland")
                .env("QT_QPA_PLATFORM", "wayland")
                .env("MOZ_ENABLE_WAYLAND", "1")
                .env("OZONE_PLATFORM", "wayland")
                .env("WINIT_UNIX_BACKEND", "wayland");
        }

        let child = cmd.spawn()?;
        self.launched_children.push(child);
        self.is_terminal_app = is_terminal_cmd(&argv[0]);
        Ok(())
    }

    fn reap_children(&mut self) {
        self.launched_children
            .retain_mut(|ch| !matches!(ch.try_wait(), Ok(Some(_))));
    }

    fn handle_resize(&mut self) {
        let (cols, rows) = term_size();
        let ch = self.render_mode.cell_h();
        let (nw, nh) = ((cols * 2).max(16), (rows * ch).max(16));
        if nw == self.w && nh == self.h {
            return;
        }
        self.w = nw;
        self.h = nh;
        self.frame = vec![0u8; (nw * nh * 4) as usize];
        self.last_cells = vec![[u64::MAX; 4]; (cols * rows) as usize];
        self.row_hashes = vec![0u64; rows as usize];
        self.new_row_hashes = vec![0u64; rows as usize];
        self.damage_full = true;
        self.full_redraw = true;
        if self.drawer.open {
            self.drawer.dirty = true;
        }
        if self.exit_dialog.open {
            self.exit_dialog.dirty = true;
        }
        self.dirty = true;
        let mode = OutMode {
            size: (nw, nh).into(),
            refresh: 60_000,
        };
        self.output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(Scale::Integer(self.scale)),
            None,
        );
        self.configure_all();
    }

    fn flush_frame_callbacks(&mut self) {
        if self.frame_cbs.is_empty() {
            return;
        }
        let ms = self.t0.elapsed().as_millis() as u32;
        for cb in self.frame_cbs.drain(..) {
            cb.done(ms);
        }
    }

    fn render_frame(&mut self) -> bool {
        if self.exit_dialog.open {
            let ch = self.render_mode.cell_h();
            let rows = (self.h / ch).max(1) as usize;
            let clear_bg = !self.has_real_windows() || !self.has_presented || self.full_redraw;
            if !clear_bg {
                let _ = self.compose_active();
            }
            let mut te = self.text_engine.take().unwrap_or_else(TextEngine::new);
            let mut ed = std::mem::take(&mut self.exit_dialog);
            let mut f = std::mem::take(&mut self.frame);
            ed.draw_to_frame(&mut te, &mut f, self.w, self.h, self.scale, clear_bg);
            self.frame = f;
            self.exit_dialog = ed;
            self.text_engine = Some(te);
            self.draw_cursor();
            present_buffer(
                &self.frame,
                (self.w * 4) as usize,
                self.w as usize,
                self.h as usize,
                self.render_mode,
                self.backend,
                self.exact_mode,
                None,
                None,
                0,
                rows,
                &mut self.full_redraw,
                &mut self.has_presented,
                &mut self.last_fg,
                &mut self.last_bg,
                &mut self.last_cells,
                &mut self.row_hashes,
                &mut self.new_row_hashes,
                &mut self.out_buf,
                &mut self.band_bufs,
                &self.render_pool,
                &mut self.stdout_writer,
            );
            return true;
        }
        if self.drawer.open {
            let ch = self.render_mode.cell_h();
            let rows = (self.h / ch).max(1) as usize;
            let clear_bg = !self.has_real_windows() || !self.has_presented || self.full_redraw;
            let win_count = self.real_window_count();
            if !clear_bg {
                let _ = self.compose_active();
            }
            let mut te = self.text_engine.take().unwrap_or_else(TextEngine::new);
            let mut d = std::mem::take(&mut self.drawer);
            let mut f = std::mem::take(&mut self.frame);
            d.draw_to_frame(
                &mut te,
                &mut f,
                self.w,
                self.h,
                self.scale,
                self.second_lang,
                self.lang_active,
                self.calendar,
                win_count,
                clear_bg,
            );
            self.frame = f;
            self.drawer = d;
            self.text_engine = Some(te);
            self.draw_cursor();
            present_buffer(
                &self.frame,
                (self.w * 4) as usize,
                self.w as usize,
                self.h as usize,
                self.render_mode,
                self.backend,
                self.exact_mode,
                None,
                None,
                0,
                rows,
                &mut self.full_redraw,
                &mut self.has_presented,
                &mut self.last_fg,
                &mut self.last_bg,
                &mut self.last_cells,
                &mut self.row_hashes,
                &mut self.new_row_hashes,
                &mut self.out_buf,
                &mut self.band_bufs,
                &self.render_pool,
                &mut self.stdout_writer,
            );
            return true;
        }
        let Some(root) = self.active_surface() else {
            return false;
        };
        let root_id = root.id();
        let ch = self.render_mode.cell_h();
        let rows = (self.h / ch).max(1) as usize;

        let cur_cursor = self.mouse.and_then(|(mx, my)| {
            if self.cursor_kind == 2 {
                None
            } else {
                Some((mx, my, self.cursor_kind, self.scale))
            }
        });

        let mut dmg_y0 = self.damage_y0;
        let mut dmg_y1 = self.damage_y1;
        let dmg_full = self.damage_full || self.full_redraw || !self.has_presented;
        for c in [self.prev_cursor, cur_cursor].into_iter().flatten() {
            let s = c.3.max(1);
            dmg_y0 = dmg_y0.min(c.1 - 8 * s);
            dmg_y1 = dmg_y1.max(c.1 + 14 * s);
        }
        let (dirty_r0, dirty_r1) = if dmg_full {
            (0usize, rows)
        } else if dmg_y0 < dmg_y1 {
            let r0 = (dmg_y0.max(0) / ch) as usize;
            let r1 = ((dmg_y1.min(self.h) + ch - 1) / ch) as usize;
            (r0.min(rows), r1.min(rows))
        } else {
            (0usize, 0usize)
        };
        self.damage_y0 = i32::MAX;
        self.damage_y1 = 0;
        self.damage_full = false;
        let prev_cur = self.prev_cursor;
        self.prev_cursor = cur_cursor;

        if !dmg_full && dirty_r0 >= dirty_r1 && self.popups.is_empty() {
            return true;
        }

        if self.popups.is_empty() {
            let mut has_sub = false;
            with_surface_tree_downward(
                &root,
                (),
                |s, _, _| {
                    if *s != root {
                        has_sub = true;
                        TraversalAction::SkipChildren
                    } else {
                        TraversalAction::DoChildren(())
                    }
                },
                |_, _, _| {},
                |_, _, _| true,
            );
            if !has_sub {
                if let Some(t) = self.tex.get(&root_id) {
                    if t.bscale == 1 && t.w == self.w && t.h == self.h && !t.has_alpha {
                        self.active_src_w = t.w;
                        self.active_src_h = t.h;
                        present_buffer(
                            &t.data,
                            t.stride as usize,
                            self.w as usize,
                            self.h as usize,
                            self.render_mode,
                            self.backend,
                            self.exact_mode,
                            cur_cursor,
                            prev_cur,
                            dirty_r0,
                            dirty_r1,
                            &mut self.full_redraw,
                            &mut self.has_presented,
                            &mut self.last_fg,
                            &mut self.last_bg,
                            &mut self.last_cells,
                            &mut self.row_hashes,
                            &mut self.new_row_hashes,
                            &mut self.out_buf,
                            &mut self.band_bufs,
                            &self.render_pool,
                            &mut self.stdout_writer,
                        );
                        return true;
                    }
                }
            }
        }

        if !self.compose_active() {
            return false;
        }
        self.draw_cursor();
        present_buffer(
            &self.frame,
            (self.w * 4) as usize,
            self.w as usize,
            self.h as usize,
            self.render_mode,
            self.backend,
            self.exact_mode,
            None,
            None,
            0,
            rows,
            &mut self.full_redraw,
            &mut self.has_presented,
            &mut self.last_fg,
            &mut self.last_bg,
            &mut self.last_cells,
            &mut self.row_hashes,
            &mut self.new_row_hashes,
            &mut self.out_buf,
            &mut self.band_bufs,
            &self.render_pool,
            &mut self.stdout_writer,
        );
        true
    }

    fn compose_active(&mut self) -> bool {
        let Some(root) = self.active_surface() else {
            return false;
        };
        let mut src_w = 0i32;
        let mut src_h = 0i32;
        with_surface_tree_downward(
            &root,
            (0, 0),
            |s, states, &(px, py)| {
                let mut loc = (px, py);
                if *s != root {
                    let sub = states.cached_state.get::<SubsurfaceCachedState>().current().location;
                    loc = (px + sub.x, py + sub.y);
                }
                TraversalAction::DoChildren(loc)
            },
            |s, _, &(ox, oy)| {
                if let Some(t) = self.tex.get(&s.id()) {
                    let bs = t.bscale.max(1);
                    let lw = (t.w + bs - 1) / bs;
                    let lh = (t.h + bs - 1) / bs;
                    src_w = src_w.max(ox + lw);
                    src_h = src_h.max(oy + lh);
                }
            },
            |_, _, _| true,
        );
        if src_w <= 0 || src_h <= 0 {
            return false;
        }
        self.active_src_w = src_w;
        self.active_src_h = src_h;

        let root_opaque_full = self
            .tex
            .get(&root.id())
            .map(|t| {
                let bs = t.bscale.max(1);
                let lw = (t.w + bs - 1) / bs;
                let lh = (t.h + bs - 1) / bs;
                !t.has_alpha && lw >= src_w && lh >= src_h
            })
            .unwrap_or(false);

        if !root_opaque_full {
            for px in self.frame.chunks_exact_mut(4) {
                px.copy_from_slice(&[46, 30, 30, 255]);
            }
        }

        let (fw, fh) = (self.w, self.h);
        blit_surface_tree(&mut self.frame, fw, fh, &self.tex, &root, (0, 0), src_w, src_h);

        for p in &self.popups {
            let geo = p.with_pending_state(|st| st.geometry);
            blit_surface_tree(
                &mut self.frame,
                fw,
                fh,
                &self.tex,
                p.wl_surface(),
                (geo.loc.x, geo.loc.y),
                src_w,
                src_h,
            );
        }
        true
    }

    /// رسم کرسر بومی (پیکان و I-Beam با حاشیه مشکی و پرشدگی سفید)
    fn draw_cursor(&mut self) {
        const ARROW: [&str; 12] = [
            "o.......", "oo......", "ooo.....", "oooo....", "ooooo...", "oooooo..", "ooooooo.",
            "oooooooo", "ooooo...", "oo.oo...", "o...oo..", "....oo..",
        ];
        const IBEAM: [&str; 12] = [
            "ooooo", "..o..", "..o..", "..o..", "..o..", "..o..", "..o..", "..o..", "..o..",
            "..o..", "..o..", "ooooo",
        ];
        let Some((mx, my)) = self.mouse else { return };
        let (shape, hx, hy): (&[&str; 12], i32, i32) = match self.cursor_kind {
            2 => return,
            1 => (&IBEAM, 2, 6),
            _ => (&ARROW, 0, 0),
        };
        let (w, h) = (self.w, self.h);
        let s = self.scale.max(1);
        let mut fill = |bx: i32, by: i32, c: u8| {
            for j in 0..s {
                for i in 0..s {
                    let (x, y) = (mx + bx * s + i, my + by * s + j);
                    if x >= 0 && y >= 0 && x < w && y < h {
                        let k = ((y * w + x) * 4) as usize;
                        self.frame[k..k + 4].copy_from_slice(&[c, c, c, 255]);
                    }
                }
            }
        };
        for (ry, row) in shape.iter().enumerate() {
            for (rx, ch) in row.bytes().enumerate() {
                if ch == b'o' {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            fill(rx as i32 - hx + dx, ry as i32 - hy + dy, 0);
                        }
                    }
                }
            }
        }
        for (ry, row) in shape.iter().enumerate() {
            for (rx, ch) in row.bytes().enumerate() {
                if ch == b'o' {
                    fill(rx as i32 - hx, ry as i32 - hy, 255);
                }
            }
        }
    }
}

#[inline]
fn cursor_pixel(mx: i32, my: i32, kind: u8, scale: i32, x: i32, y: i32) -> Option<u8> {
    const ARROW: [&[u8]; 12] = [
        b"o.......", b"oo......", b"ooo.....", b"oooo....", b"ooooo...", b"oooooo..",
        b"ooooooo.", b"oooooooo", b"ooooo...", b"oo.oo...", b"o...oo..", b"....oo..",
    ];
    const IBEAM: [&[u8]; 12] = [
        b"ooooo", b"..o..", b"..o..", b"..o..", b"..o..", b"..o..",
        b"..o..", b"..o..", b"..o..", b"..o..", b"..o..", b"ooooo",
    ];
    let (shape, hx, hy, sw): (&[&[u8]; 12], i32, i32, i32) = match kind {
        2 => return None,
        1 => (&IBEAM, 2, 6, 5),
        _ => (&ARROW, 0, 0, 8),
    };
    let s = scale.max(1);
    let bx = (x - mx).div_euclid(s) + hx;
    let by = (y - my).div_euclid(s) + hy;
    if bx < -1 || by < -1 || bx > sw || by > 12 {
        return None;
    }
    if bx >= 0 && by >= 0 && bx < sw && by < 12 && shape[by as usize][bx as usize] == b'o' {
        return Some(255);
    }
    for dy in -1..=1 {
        let ny = by + dy;
        if ny < 0 || ny >= 12 {
            continue;
        }
        for dx in -1..=1 {
            let nx = bx + dx;
            if nx >= 0 && nx < sw && shape[ny as usize][nx as usize] == b'o' {
                return Some(0);
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
struct RenderJob {
    src_ptr: usize,
    src_len: usize,
    stride: usize,
    cols: usize,
    y_base: usize,
    y_limit: usize,
    ch: usize,
    mode: RenderMode,
    backend: ColorBackend,
    exact: bool,
    tol: u8,
    force: bool,
    cursor: Option<(i32, i32, u8, i32)>,
    c_bounds: (i32, i32, i32, i32),
    cells_ptr: usize,
    cells_len: usize,
    chunk_rows: usize,
    active_bands: usize,
    band_bufs_ptr: usize,
}

struct PoolState {
    gen: u64,
    shutdown: bool,
    job: Option<RenderJob>,
}

struct PoolShared {
    state: Mutex<PoolState>,
    wake_workers: Condvar,
    done: Mutex<usize>,
    wake_main: Condvar,
}

struct RenderPool {
    num_threads: usize,
    shared: Arc<PoolShared>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl RenderPool {
    fn new() -> Self {
        let num_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(8)
            .max(1);
        let shared = Arc::new(PoolShared {
            state: Mutex::new(PoolState {
                gen: 0,
                shutdown: false,
                job: None,
            }),
            wake_workers: Condvar::new(),
            done: Mutex::new(0),
            wake_main: Condvar::new(),
        });
        let num_workers = num_threads.saturating_sub(1);
        let mut handles = Vec::with_capacity(num_workers);

        for worker_id in 1..num_threads {
            let sh = Arc::clone(&shared);
            let h = std::thread::spawn(move || {
                let mut my_gen = 0u64;
                loop {
                    let job = {
                        let mut st = sh.state.lock().unwrap();
                        while st.gen == my_gen && !st.shutdown {
                            st = sh.wake_workers.wait(st).unwrap();
                        }
                        if st.shutdown {
                            return;
                        }
                        my_gen = st.gen;
                        st.job.unwrap()
                    };

                    if worker_id < job.active_bands {
                        let y_start = job.y_base + worker_id * job.chunk_rows;
                        let y_end = (y_start + job.chunk_rows).min(job.y_limit);
                        if y_start < y_end {
                            unsafe {
                                let src = std::slice::from_raw_parts(
                                    job.src_ptr as *const u8,
                                    job.src_len,
                                );
                                let all_cells = std::slice::from_raw_parts_mut(
                                    job.cells_ptr as *mut [u64; 4],
                                    job.cells_len,
                                );
                                let band_cells =
                                    &mut all_cells[y_start * job.cols..y_end * job.cols];
                                let band_buf =
                                    &mut *(job.band_bufs_ptr as *mut Vec<u8>).add(worker_id);
                                let mut fg = ActiveColor::None;
                                let mut bg = ActiveColor::None;
                                render_band(
                                    src,
                                    job.stride,
                                    job.cols,
                                    job.ch,
                                    y_start,
                                    y_end,
                                    job.mode,
                                    job.backend,
                                    job.exact,
                                    job.tol,
                                    job.force,
                                    job.cursor,
                                    job.c_bounds,
                                    band_cells,
                                    &mut fg,
                                    &mut bg,
                                    band_buf,
                                );
                            }
                        }
                    }

                    let mut done = sh.done.lock().unwrap();
                    *done += 1;
                    if *done == num_workers {
                        sh.wake_main.notify_one();
                    }
                }
            });
            handles.push(h);
        }

        Self {
            num_threads,
            shared,
            handles,
        }
    }

    fn dispatch(&self, job: RenderJob) {
        let num_workers = self.num_threads.saturating_sub(1);
        if num_workers > 0 {
            *self.shared.done.lock().unwrap() = 0;
            {
                let mut st = self.shared.state.lock().unwrap();
                st.job = Some(job);
                st.gen += 1;
            }
            self.shared.wake_workers.notify_all();
        }

        if job.active_bands > 0 {
            let y_start = job.y_base;
            let y_end = (y_start + job.chunk_rows).min(job.y_limit);
            if y_start < y_end {
                unsafe {
                    let src = std::slice::from_raw_parts(job.src_ptr as *const u8, job.src_len);
                    let all_cells = std::slice::from_raw_parts_mut(
                        job.cells_ptr as *mut [u64; 4],
                        job.cells_len,
                    );
                    let band_cells = &mut all_cells[y_start * job.cols..y_end * job.cols];
                    let band_buf = &mut *(job.band_bufs_ptr as *mut Vec<u8>);
                    let mut fg = ActiveColor::None;
                    let mut bg = ActiveColor::None;
                    render_band(
                        src,
                        job.stride,
                        job.cols,
                        job.ch,
                        y_start,
                        y_end,
                        job.mode,
                        job.backend,
                        job.exact,
                        job.tol,
                        job.force,
                        job.cursor,
                        job.c_bounds,
                        band_cells,
                        &mut fg,
                        &mut bg,
                        band_buf,
                    );
                }
            }
        }

        if num_workers > 0 {
            let mut done = self.shared.done.lock().unwrap();
            while *done < num_workers {
                done = self.shared.wake_main.wait(done).unwrap();
            }
        }
    }
}

impl Drop for RenderPool {
    fn drop(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.shutdown = true;
        }
        self.shared.wake_workers.notify_all();
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

struct StdoutWriter {
    to_writer: Option<SyncSender<Vec<u8>>>,
    from_writer: Receiver<Vec<u8>>,
    in_flight: bool,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl StdoutWriter {
    fn new() -> Self {
        let (to_tx, to_rx) = mpsc::sync_channel::<Vec<u8>>(1);
        let (from_tx, from_rx) = mpsc::sync_channel::<Vec<u8>>(1);
        let handle = std::thread::spawn(move || {
            let so = std::io::stdout();
            while let Ok(buf) = to_rx.recv() {
                {
                    let mut lock = so.lock();
                    let _ = lock.write_all(&buf);
                    let _ = lock.flush();
                }
                if from_tx.send(buf).is_err() {
                    break;
                }
            }
        });
        Self {
            to_writer: Some(to_tx),
            from_writer: from_rx,
            in_flight: false,
            handle: Some(handle),
        }
    }

    fn submit(&mut self, buf: &mut Vec<u8>) {
        let recycled = if self.in_flight {
            self.from_writer
                .recv()
                .unwrap_or_else(|_| Vec::with_capacity(1 << 16))
        } else {
            Vec::with_capacity(1 << 16)
        };
        let to_send = std::mem::replace(buf, recycled);
        if let Some(ref tx) = self.to_writer {
            if tx.send(to_send).is_ok() {
                self.in_flight = true;
            }
        }
    }
}

impl Drop for StdoutWriter {
    fn drop(&mut self) {
        self.to_writer.take();
        if self.in_flight {
            let _ = self.from_writer.recv();
            self.in_flight = false;
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[inline]
fn flush_space_run(buf: &mut Vec<u8>, run: &mut usize) {
    let n = *run;
    if n == 0 {
        return;
    }
    *run = 0;
    if n <= 5 {
        for _ in 0..n {
            buf.push(b' ');
        }
    } else {
        buf.push(b' ');
        buf.extend_from_slice(b"\x1B[");
        write_usize(buf, n - 1);
        buf.push(b'b');
    }
}

fn compute_row_hashes_range(
    src: &[u8],
    stride: usize,
    cols: usize,
    ch: usize,
    r0: usize,
    r1: usize,
    out_hashes: &mut [u64],
) {
    const DIFF_MASK: u64 = 0x00F8_F8F8_00F8_F8F8;
    let step = if cols > 96 { 2 } else { 1 };
    for cy in r0..r1 {
        let base_y = cy * ch * stride;
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut cx = 0;
        while cx < cols {
            let off = base_y + cx * 8;
            let u0 = u64::from_le_bytes(src[off..off + 8].try_into().unwrap()) & DIFF_MASK;
            let u1 =
                u64::from_le_bytes(src[off + stride..off + stride + 8].try_into().unwrap())
                    & DIFF_MASK;
            let u2 = u64::from_le_bytes(
                src[off + stride * 2..off + stride * 2 + 8]
                    .try_into()
                    .unwrap(),
            ) & DIFF_MASK;
            let u3 = if ch == 4 {
                u64::from_le_bytes(
                    src[off + stride * 3..off + stride * 3 + 8]
                        .try_into()
                        .unwrap(),
                ) & DIFF_MASK
            } else {
                0
            };
            h = (h ^ u0).wrapping_mul(0x100_0000_01b3);
            h = (h ^ u1).wrapping_mul(0x100_0000_01b3);
            h = (h ^ u2).wrapping_mul(0x100_0000_01b3);
            h = (h ^ u3).wrapping_mul(0x100_0000_01b3);
            cx += step;
        }
        out_hashes[cy] = h;
    }
}

fn detect_scroll(prev: &[u64], cur: &[u64]) -> Option<(bool, usize, usize, usize)> {
    let rows = prev.len();
    if rows < 10 || cur.len() != rows {
        return None;
    }
    let unchanged = (0..rows).filter(|&y| prev[y] == cur[y]).count();
    if unchanged * 3 >= rows * 2 {
        return None;
    }

    let max_d = (rows / 2).min(16);
    let min_region = (rows / 3).max(6);
    let mut best: Option<(usize, bool, usize, usize, usize)> = None;

    for d in 1..=max_d {
        let mut run_start = 0usize;
        let mut run_saved = 0usize;
        for y in 0..=rows - d {
            let matched = y < rows - d && cur[y] == prev[y + d];
            if matched {
                if cur[y] != prev[y] {
                    run_saved += 1;
                }
            } else {
                let run_len = y - run_start;
                if run_len + d >= min_region && run_saved >= 4 {
                    if best.map_or(true, |b| run_saved > b.0) {
                        best = Some((run_saved, true, d, run_start, y + d));
                    }
                }
                run_start = y + 1;
                run_saved = 0;
            }
        }

        let mut run_start = 0usize;
        let mut run_saved = 0usize;
        for y in 0..=rows - d {
            let matched = y < rows - d && cur[y + d] == prev[y];
            if matched {
                if cur[y + d] != prev[y + d] {
                    run_saved += 1;
                }
            } else {
                let run_len = y - run_start;
                if run_len + d >= min_region && run_saved >= 4 {
                    if best.map_or(true, |b| run_saved > b.0) {
                        best = Some((run_saved, false, d, run_start, y + d));
                    }
                }
                run_start = y + 1;
                run_saved = 0;
            }
        }
    }

    best.map(|(_, up, d, top, bot)| (up, d, top, bot))
}

#[allow(clippy::too_many_arguments)]
fn render_band(
    src: &[u8],
    stride: usize,
    cols: usize,
    ch: usize,
    y_start: usize,
    y_end: usize,
    mode: RenderMode,
    backend: ColorBackend,
    exact: bool,
    tol: u8,
    force: bool,
    cursor: Option<(i32, i32, u8, i32)>,
    c_bounds: (i32, i32, i32, i32),
    band_cells: &mut [[u64; 4]],
    local_fg: &mut ActiveColor,
    local_bg: &mut ActiveColor,
    buf: &mut Vec<u8>,
) {
    const RGB_MASK: u64 = 0x00FF_FFFF_00FF_FFFF;
    const DIFF_MASK: u64 = 0x00F8_F8F8_00F8_F8F8;
    let (c_min_x, c_max_x, c_min_y, c_max_y) = c_bounds;
    let (mut ly, mut lx) = (usize::MAX, usize::MAX);
    let mut space_run = 0usize;
    let mut space_bg: (u8, u8, u8) = (0, 0, 0);

    for cy in y_start..y_end {
        let py0 = cy * ch;
        let row_in_cur = cursor.is_some()
            && (py0 as i32) + (ch as i32) >= c_min_y
            && (py0 as i32) <= c_max_y;
        let base_y = py0 * stride;
        let local_row_off = (cy - y_start) * cols;

        for cx in 0..cols {
            let px0 = cx * 2;
            let off = base_y + px0 * 4;
            let mut u0 = u64::from_le_bytes(src[off..off + 8].try_into().unwrap()) & RGB_MASK;
            let mut u1 =
                u64::from_le_bytes(src[off + stride..off + stride + 8].try_into().unwrap())
                    & RGB_MASK;
            let mut u2 = u64::from_le_bytes(
                src[off + stride * 2..off + stride * 2 + 8]
                    .try_into()
                    .unwrap(),
            ) & RGB_MASK;
            let mut u3 = if ch == 4 {
                u64::from_le_bytes(
                    src[off + stride * 3..off + stride * 3 + 8]
                        .try_into()
                        .unwrap(),
                ) & RGB_MASK
            } else {
                0
            };

            if row_in_cur && (px0 as i32) + 2 >= c_min_x && (px0 as i32) <= c_max_x {
                if let Some((mx, my, ckind, cscale)) = cursor {
                    let mut rows_u = [u0, u1, u2, u3];
                    for ry in 0..ch {
                        let y = (py0 + ry) as i32;
                        if let Some(c) = cursor_pixel(mx, my, ckind, cscale, px0 as i32, y) {
                            let p = (c as u64) | ((c as u64) << 8) | ((c as u64) << 16);
                            rows_u[ry] = (rows_u[ry] & 0xFFFF_FFFF_0000_0000) | p;
                        }
                        if let Some(c) = cursor_pixel(mx, my, ckind, cscale, (px0 + 1) as i32, y) {
                            let p = ((c as u64) | ((c as u64) << 8) | ((c as u64) << 16)) << 32;
                            rows_u[ry] = (rows_u[ry] & 0x0000_0000_FFFF_FFFF) | p;
                        }
                    }
                    u0 = rows_u[0];
                    u1 = rows_u[1];
                    u2 = rows_u[2];
                    u3 = rows_u[3];
                }
            }

            let q0 = u0 & DIFF_MASK;
            let q1 = u1 & DIFF_MASK;
            let q2 = u2 & DIFF_MASK;
            let q3 = u3 & DIFF_MASK;
            let cur = [q0, q1, q2, q3];
            let idx = local_row_off + cx;
            if !force && band_cells[idx] == cur {
                flush_space_run(buf, &mut space_run);
                continue;
            }
            band_cells[idx] = cur;

            let is_solid = (q0 as u32) == ((q0 >> 32) as u32)
                && q0 == q1
                && q1 == q2
                && (ch == 3 || q2 == q3);

            let (val, fg, bg) = if is_solid {
                let bg = (
                    ((u0 >> 16) & 0xFF) as u8,
                    ((u0 >> 8) & 0xFF) as u8,
                    (u0 & 0xFF) as u8,
                );
                (EMPTY_CHAR, bg, bg)
            } else {
                let px8 = [
                    [((u0 >> 16) & 0xFF) as u8, ((u0 >> 8) & 0xFF) as u8, (u0 & 0xFF) as u8],
                    [((u0 >> 48) & 0xFF) as u8, ((u0 >> 40) & 0xFF) as u8, ((u0 >> 32) & 0xFF) as u8],
                    [((u1 >> 16) & 0xFF) as u8, ((u1 >> 8) & 0xFF) as u8, (u1 & 0xFF) as u8],
                    [((u1 >> 48) & 0xFF) as u8, ((u1 >> 40) & 0xFF) as u8, ((u1 >> 32) & 0xFF) as u8],
                    [((u2 >> 16) & 0xFF) as u8, ((u2 >> 8) & 0xFF) as u8, (u2 & 0xFF) as u8],
                    [((u2 >> 48) & 0xFF) as u8, ((u2 >> 40) & 0xFF) as u8, ((u2 >> 32) & 0xFF) as u8],
                    [((u3 >> 16) & 0xFF) as u8, ((u3 >> 8) & 0xFF) as u8, (u3 & 0xFF) as u8],
                    [((u3 >> 48) & 0xFF) as u8, ((u3 >> 40) & 0xFF) as u8, ((u3 >> 32) & 0xFF) as u8],
                ];
                match mode {
                    RenderMode::Octant => {
                        let (mask, fg, bg) = if exact {
                            cluster_octant_exact(&px8)
                        } else {
                            cluster_octant_fast(&px8)
                        };
                        (mask_to_octant(mask), fg, bg)
                    }
                    RenderMode::Sextant => {
                        let px6 = [px8[0], px8[1], px8[2], px8[3], px8[4], px8[5]];
                        let (mask, fg, bg) = if exact {
                            cluster_sextant_exact(&px6)
                        } else {
                            cluster_sextant_fast(&px6)
                        };
                        (mask_to_sextant(mask), fg, bg)
                    }
                    RenderMode::Braille => {
                        let (mask, fg, bg) = if exact {
                            cluster_braille_exact(&px8)
                        } else {
                            cluster_braille_fast(&px8)
                        };
                        (mask_to_braille(mask), fg, bg)
                    }
                }
            };

            if space_run > 0 {
                let same_run = val == EMPTY_CHAR
                    && ly == cy
                    && cx == lx.wrapping_add(1)
                    && space_bg.0.abs_diff(bg.0) <= tol
                    && space_bg.1.abs_diff(bg.1) <= tol
                    && space_bg.2.abs_diff(bg.2) <= tol;
                if same_run {
                    space_run += 1;
                    lx = cx;
                    continue;
                }
                flush_space_run(buf, &mut space_run);
            }

            if ly == cy {
                let next_x = lx.wrapping_add(1);
                if cx != next_x {
                    if cx > next_x {
                        let dx = cx - next_x;
                        buf.extend_from_slice(b"\x1B[");
                        if dx > 1 {
                            write_usize(buf, dx);
                        }
                        buf.push(b'C');
                    } else {
                        buf.extend_from_slice(b"\x1B[");
                        write_usize(buf, cy + 1);
                        buf.push(b';');
                        write_usize(buf, cx + 1);
                        buf.push(b'H');
                    }
                }
            } else {
                buf.extend_from_slice(b"\x1B[");
                write_usize(buf, cy + 1);
                buf.push(b';');
                write_usize(buf, cx + 1);
                buf.push(b'H');
            }
            ly = cy;
            lx = cx;

            apply_colors_pair(buf, backend, local_fg, local_bg, fg, bg, val != EMPTY_CHAR, tol);
            if val == EMPTY_CHAR {
                space_run = 1;
                space_bg = bg;
            } else {
                let ch_u = std::char::from_u32(val).unwrap_or(' ');
                let mut cb = [0u8; 4];
                buf.extend_from_slice(ch_u.encode_utf8(&mut cb).as_bytes());
            }
        }
        flush_space_run(buf, &mut space_run);
    }
}

#[allow(clippy::too_many_arguments)]
fn present_buffer(
    src: &[u8],
    stride: usize,
    w: usize,
    h: usize,
    mode: RenderMode,
    backend: ColorBackend,
    exact: bool,
    cursor: Option<(i32, i32, u8, i32)>,
    prev_cursor: Option<(i32, i32, u8, i32)>,
    dirty_r0: usize,
    dirty_r1: usize,
    full_redraw: &mut bool,
    has_presented: &mut bool,
    last_fg: &mut ActiveColor,
    last_bg: &mut ActiveColor,
    last_cells: &mut [[u64; 4]],
    row_hashes: &mut Vec<u64>,
    new_row_hashes: &mut Vec<u64>,
    out_buf: &mut Vec<u8>,
    band_bufs: &mut Vec<Vec<u8>>,
    render_pool: &RenderPool,
    stdout_writer: &mut StdoutWriter,
) {
    let ch = mode.cell_h() as usize;
    let cols = w / 2;
    let rows = h / ch;
    if cols == 0
        || rows == 0
        || last_cells.len() < rows * cols
        || src.len() < (rows * ch - 1) * stride + cols * 8
    {
        return;
    }

    let mut y_base = dirty_r0.min(rows);
    let mut y_limit = dirty_r1.min(rows);
    if *full_redraw || !*has_presented {
        y_base = 0;
        y_limit = rows;
    }
    let dirty_rows = y_limit.saturating_sub(y_base);
    if dirty_rows == 0 {
        return;
    }

    out_buf.clear();
    out_buf.extend_from_slice(b"\x1B[?2026h");
    if *full_redraw || !*has_presented {
        out_buf.extend_from_slice(b"\x1B[0m\x1B[2J\x1B[H");
        *last_fg = ActiveColor::None;
        *last_bg = ActiveColor::None;
        *full_redraw = true;
    }
    let force = *full_redraw;
    let header_len = out_buf.len();

    let mut scrolled = false;
    if !force && dirty_rows * 5 >= rows * 2 && row_hashes.len() == rows {
        new_row_hashes.resize(rows, 0);
        compute_row_hashes_range(src, stride, cols, ch, 0, rows, new_row_hashes);
        if let Some((scroll_up, d, top, bot)) = detect_scroll(row_hashes, new_row_hashes) {
            scrolled = true;
            out_buf.extend_from_slice(b"\x1B[0m");
            if top == 0 && bot == rows {
                out_buf.extend_from_slice(b"\x1B[");
                write_usize(out_buf, d);
                out_buf.push(if scroll_up { b'S' } else { b'T' });
            } else {
                out_buf.extend_from_slice(b"\x1B[");
                write_usize(out_buf, top + 1);
                out_buf.push(b';');
                write_usize(out_buf, bot);
                out_buf.push(b'r');
                out_buf.extend_from_slice(b"\x1B[");
                write_usize(out_buf, d);
                out_buf.push(if scroll_up { b'S' } else { b'T' });
                out_buf.extend_from_slice(b"\x1B[r");
            }
            *last_fg = ActiveColor::None;
            *last_bg = ActiveColor::None;

            if scroll_up {
                last_cells.copy_within((top + d) * cols..bot * cols, top * cols);
                for cell in &mut last_cells[(bot - d) * cols..bot * cols] {
                    *cell = [u64::MAX; 4];
                }
            } else {
                last_cells.copy_within(top * cols..(bot - d) * cols, (top + d) * cols);
                for cell in &mut last_cells[top * cols..(top + d) * cols] {
                    *cell = [u64::MAX; 4];
                }
            }

            if let Some((_, py, _, ps)) = prev_cursor {
                let s = ps.max(1);
                let pr0 = ((py - 8 * s).max(0) / ch as i32) as usize;
                let pr1 = (((py + 14 * s).min(h as i32) + ch as i32 - 1) / ch as i32) as usize;
                for r in pr0.min(rows)..pr1.min(rows) {
                    if r >= top && r < bot {
                        let shifted = if scroll_up {
                            r.checked_sub(d).filter(|&sr| sr >= top)
                        } else {
                            let sr = r + d;
                            (sr < bot).then_some(sr)
                        };
                        if let Some(sr) = shifted {
                            for cell in &mut last_cells[sr * cols..(sr + 1) * cols] {
                                *cell = [u64::MAX; 4];
                            }
                        }
                    }
                }
            }
            y_base = 0;
            y_limit = rows;
        }
        std::mem::swap(row_hashes, new_row_hashes);
    } else {
        row_hashes.resize(rows, 0);
        compute_row_hashes_range(src, stride, cols, ch, y_base, y_limit, row_hashes);
    }

    let tol: u8 = if scrolled || (!force && dirty_rows * 5 >= rows * 3) {
        24
    } else {
        14
    };

    let c_bounds = if let Some((mx, my, _, s)) = cursor {
        let s = s.max(1);
        (mx - 4 * s, mx + 10 * s, my - 8 * s, my + 14 * s)
    } else {
        (1, 0, 1, 0)
    };

    let scan_rows = y_limit.saturating_sub(y_base);
    let threads = if scan_rows < 16 || render_pool.num_threads <= 1 {
        1
    } else {
        render_pool.num_threads.min(scan_rows / 4).max(1)
    };

    if threads <= 1 {
        render_band(
            src,
            stride,
            cols,
            ch,
            y_base,
            y_limit,
            mode,
            backend,
            exact,
            tol,
            force,
            cursor,
            c_bounds,
            &mut last_cells[y_base * cols..y_limit * cols],
            last_fg,
            last_bg,
            out_buf,
        );
    } else {
        if band_bufs.len() < threads {
            band_bufs.resize_with(threads, || Vec::with_capacity(8192));
        }
        let chunk_rows = (scan_rows + threads - 1) / threads;
        let active_bands = (scan_rows + chunk_rows - 1) / chunk_rows;
        for b in &mut band_bufs[..active_bands] {
            b.clear();
        }
        let job = RenderJob {
            src_ptr: src.as_ptr() as usize,
            src_len: src.len(),
            stride,
            cols,
            y_base,
            y_limit,
            ch,
            mode,
            backend,
            exact,
            tol,
            force,
            cursor,
            c_bounds,
            cells_ptr: last_cells.as_mut_ptr() as usize,
            cells_len: rows * cols,
            chunk_rows,
            active_bands,
            band_bufs_ptr: band_bufs.as_mut_ptr() as usize,
        };
        render_pool.dispatch(job);

        for b in &band_bufs[..active_bands] {
            if !b.is_empty() {
                out_buf.extend_from_slice(b);
            }
        }
        *last_fg = ActiveColor::None;
        *last_bg = ActiveColor::None;
    }

    *full_redraw = false;
    *has_presented = true;
    if !force && !scrolled && out_buf.len() == header_len {
        return;
    }
    out_buf.extend_from_slice(b"\x1B[?2026l");
    stdout_writer.submit(out_buf);
}

fn blit_surface_tree(
    frame: &mut [u8],
    fw: i32,
    fh: i32,
    tex: &HashMap<ObjectId, Tex>,
    root: &WlSurface,
    origin: (i32, i32),
    src_w: i32,
    src_h: i32,
) {
    let sw = src_w.max(1) as i64;
    let sh = src_h.max(1) as i64;
    let fwl = fw as i64;
    let fhl = fh as i64;
    with_surface_tree_downward(
        root,
        origin,
        |s, states, &(px, py)| {
            let mut loc = (px, py);
            if s != root {
                let sub = states.cached_state.get::<SubsurfaceCachedState>().current().location;
                loc = (px + sub.x, py + sub.y);
            }
            TraversalAction::DoChildren(loc)
        },
        |s, _, &(ox, oy)| {
            if let Some(t) = tex.get(&s.id()) {
                let bs = t.bscale.max(1);
                let lw = ((t.w + bs - 1) / bs).max(1) as i64;
                let lh = ((t.h + bs - 1) / bs).max(1) as i64;

                let dx0 = ((ox as i64 * fwl) / sw) as i32;
                let dy0 = ((oy as i64 * fhl) / sh) as i32;
                let dx1 = (((ox as i64 + lw) * fwl + sw - 1) / sw) as i32;
                let dy1 = (((oy as i64 + lh) * fhl + sh - 1) / sh) as i32;
                let dst_w = (dx1 - dx0).max(1) as i64;
                let dst_h = (dy1 - dy0).max(1) as i64;

                let x0 = dx0.max(0);
                let y0 = dy0.max(0);
                let x1 = dx1.min(fw);
                let y1 = dy1.min(fh);
                if x0 >= x1 || y0 >= y1 {
                    return;
                }

                // مسیر سریع ۱:۱ بدون آلفا (memcpy سطری)
                if !t.has_alpha && dst_w == t.w as i64 && dst_h == t.h as i64 {
                    let row_bytes = ((x1 - x0) * 4) as usize;
                    let sx_off = ((x0 - dx0) * 4) as usize;
                    for dy in y0..y1 {
                        let sy = (dy - dy0) as usize;
                        let si = sy * t.stride as usize + sx_off;
                        let di = ((dy * fw + x0) * 4) as usize;
                        frame[di..di + row_bytes].copy_from_slice(&t.data[si..si + row_bytes]);
                    }
                    return;
                }

                // جدول LUT افقی برای حذف تقسیم از حلقهٔ داخلی پیکسل‌ها
                let tw = t.w as i64;
                let th = t.h as i64;
                let sx_lut: Vec<usize> = (x0..x1)
                    .map(|dx| ((((dx - dx0) as i64 * tw) / dst_w).clamp(0, tw - 1) as usize) * 4)
                    .collect();

                for dy in y0..y1 {
                    let sy = (((dy - dy0) as i64 * th) / dst_h).clamp(0, th - 1) as usize;
                    let src_row = sy * t.stride as usize;
                    let dst_row = ((dy * fw + x0) * 4) as usize;
                    if !t.has_alpha {
                        for (k, &sx4) in sx_lut.iter().enumerate() {
                            let si = src_row + sx4;
                            let di = dst_row + k * 4;
                            frame[di..di + 4].copy_from_slice(&t.data[si..si + 4]);
                        }
                    } else {
                        for (k, &sx4) in sx_lut.iter().enumerate() {
                            let si = src_row + sx4;
                            let a = t.data[si + 3] as u32;
                            if a == 0 {
                                continue;
                            }
                            let di = dst_row + k * 4;
                            if a == 255 {
                                frame[di..di + 4].copy_from_slice(&t.data[si..si + 4]);
                            } else {
                                let inv = 255 - a;
                                frame[di] = ((t.data[si] as u32 * a + frame[di] as u32 * inv) / 255) as u8;
                                frame[di + 1] = ((t.data[si + 1] as u32 * a + frame[di + 1] as u32 * inv) / 255) as u8;
                                frame[di + 2] = ((t.data[si + 2] as u32 * a + frame[di + 2] as u32 * inv) / 255) as u8;
                                frame[di + 3] = 255;
                            }
                        }
                    }
                }
            }
        },
        |_, _, _| true,
    );
}

impl WlRun {
    fn process_pending_selection(&mut self) {
        let Some((seat, mime_type)) = self.pending_selection.take() else {
            return;
        };

        let Ok((reader, writer)) = UnixStream::pair() else {
            return;
        };

        let fd: OwnedFd = writer.into();
        if request_data_device_client_selection(&seat, mime_type, fd).is_err() {
            return;
        }
        let _ = self.dh.flush_clients();

        let tx = self.clipboard_tx.clone();
        std::thread::spawn(move || {
            let mut reader = reader;
            let _ = reader.set_read_timeout(Some(Duration::from_millis(1500)));
            let mut data = Vec::new();
            if (&mut reader)
                .take(16 * 1024 * 1024)
                .read_to_end(&mut data)
                .is_ok()
            {
                if let Ok(text) = String::from_utf8(data) {
                    if !text.is_empty() {
                        let _ = tx.send(ClipboardMsg::FromClient(text));
                    }
                }
            }
        });
    }

    fn sync_system_clipboard(&mut self) {
        while let Ok(msg) = self.clipboard_rx.try_recv() {
            match msg {
                ClipboardMsg::FromClient(text) => {
                    if self.clipboard_text.as_deref() != Some(text.as_str()) {
                        self.clipboard_text = Some(text.clone());
                        emit_osc52(&text);
                        let _ = self.sys_push_tx.send(text);
                    }
                }
                ClipboardMsg::FromSystem(text) => {
                    if self.clipboard_text.as_deref() != Some(text.as_str()) {
                        self.clipboard_text = Some(text);
                        set_data_device_selection::<WlRun>(
                            &self.dh,
                            &self.seat,
                            CLIP_MIME_TYPES.iter().map(|mime| (*mime).to_string()).collect(),
                            (),
                        );
                    }
                }
            }
        }
    }
}

impl CompositorHandler for WlRun {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor
    }
    fn commit(&mut self, surface: &WlSurface) {
        let mut to_process = Vec::new();
        with_surface_tree_downward(
            surface,
            (),
            |_, _, _| TraversalAction::DoChildren(()),
            |s, _, _| to_process.push(s.clone()),
            |_, _, _| true,
        );

        for s in to_process {
            let id = s.id();
            let (assignment, cbs, bscale, damages) = with_states(&s, |states| {
                let mut guard = states.cached_state.get::<SurfaceAttributes>();
                let cur = guard.current();
                let cbs: Vec<WlCallback> = cur.frame_callbacks.drain(..).collect();
                let dmg: Vec<Damage> = cur.damage.drain(..).collect();
                (cur.buffer.take(), cbs, cur.buffer_scale, dmg)
            });
            self.frame_cbs.extend(cbs);
            let bs = bscale.max(1);
            if damages.is_empty() {
                if assignment.is_some() {
                    self.damage_full = true;
                }
            } else {
                for dmg in damages {
                    let (y0, y1) = match dmg {
                        Damage::Buffer(r) => {
                            if r.size.w <= 0 || r.size.h <= 0 { continue; }
                            (r.loc.y, r.loc.y.saturating_add(r.size.h))
                        }
                        Damage::Surface(r) => {
                            if r.size.w <= 0 || r.size.h <= 0 { continue; }
                            (r.loc.y.saturating_mul(bs), r.loc.y.saturating_add(r.size.h).saturating_mul(bs))
                        }
                    };
                    self.damage_y0 = self.damage_y0.min(y0);
                    self.damage_y1 = self.damage_y1.max(y1);
                }
            }

            match assignment {
                Some(BufferAssignment::NewBuffer(buffer)) => {
                    let ok = with_buffer_contents(&buffer, |ptr, len, d| {
                        let (w, h, stride, off) = (d.width, d.height, d.stride, d.offset);
                        if w <= 0 || h <= 0 || stride < w * 4 {
                            return false;
                        }
                        let byte_len = (stride * h) as usize;
                        let need = off as usize + byte_len;
                        if need > len {
                            return false;
                        }
                        let src = unsafe {
                            std::slice::from_raw_parts(ptr.add(off as usize), byte_len)
                        };
                        let has_alpha = d.format == ShmFormat::Argb8888;
                        let bs = bscale.max(1);
                        if let Some(t) = self.tex.get_mut(&id) {
                            t.w = w;
                            t.h = h;
                            t.stride = stride;
                            t.has_alpha = has_alpha;
                            t.bscale = bs;
                            if t.data.len() != byte_len {
                                t.data.resize(byte_len, 0);
                            }
                            t.data.copy_from_slice(src);
                        } else {
                            self.tex.insert(
                                id.clone(),
                                Tex {
                                    w,
                                    h,
                                    stride,
                                    has_alpha,
                                    bscale: bs,
                                    data: src.to_vec(),
                                },
                            );
                        }
                        true
                    });
                    if matches!(ok, Ok(true)) {
                        self.dirty = true;
                    }
                    buffer.release();
                }
                Some(BufferAssignment::Removed) => {
                    if self.tex.remove(&id).is_some() {
                        self.dirty = true;
                    }
                }
                None => {}
            }
        }
        let _ = self.dh.flush_clients();
    }
}

impl BufferHandler for WlRun {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for WlRun {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for WlRun {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_state
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.output.enter(surface.wl_surface());
        self.toplevels.push(surface);
        if self.drawer.open && self.has_real_windows() {
            self.drawer.close_drawer();
        }
        self.configure_all();
        self.sync_focus();
        self.damage_full = true;
        self.full_redraw = true;
        self.dirty = true;
    }
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let id = surface.wl_surface().id();
        self.toplevels.retain(|t| t.wl_surface().id() != id);
        self.tex.remove(&id);
        if self.xwayland_id.as_ref() == Some(&id) {
            self.xwayland_id = None;
        }
        self.sync_focus();
        if !self.has_real_windows() && self.drawer_only_mode {
            self.drawer.open_drawer(self.second_lang);
        }
        self.damage_full = true;
        self.full_redraw = true;
        self.dirty = true;
    }
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        surface.with_pending_state(|st| {
            st.geometry = positioner.get_geometry();
        });
        let _ = surface.send_configure();
        self.output.enter(surface.wl_surface());
        self.popups.push(surface);
        self.damage_full = true;
        self.dirty = true;
    }
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        let id = surface.wl_surface().id();
        self.popups.retain(|p| p.wl_surface().id() != id);
        self.tex.remove(&id);
        self.damage_full = true;
        self.dirty = true;
    }
    fn grab(&mut self, _s: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}
    fn reposition_request(&mut self, s: PopupSurface, p: PositionerState, token: u32) {
        s.with_pending_state(|st| st.geometry = p.get_geometry());
        s.send_repositioned(token);
        self.damage_full = true;
        self.dirty = true;
    }
    fn maximize_request(&mut self, _surface: ToplevelSurface) {
        self.configure_all();
    }
    fn fullscreen_request(&mut self, _surface: ToplevelSurface, _output: Option<WlOutput>) {
        self.configure_all();
    }
}

impl SeatHandler for WlRun {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<WlRun> {
        &mut self.seat_state
    }
    fn focus_changed(&mut self, seat: &Seat<WlRun>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client);
    }
    fn cursor_image(&mut self, _seat: &Seat<WlRun>, image: CursorImageStatus) {
        self.cursor_kind = match &image {
            CursorImageStatus::Hidden => 2,
            CursorImageStatus::Named(icon) => {
                let n = format!("{:?}", icon);
                if n.contains("Text") { 1 } else { 0 }
            }
            _ => 0,
        };
        self.dirty = true;
    }
}

impl OutputHandler for WlRun {}

impl XdgDecorationHandler for WlRun {
    fn new_decoration(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        t.send_configure();
    }
    fn request_mode(&mut self, t: ToplevelSurface, _m: DecoMode) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        t.send_configure();
    }
    fn unset_mode(&mut self, t: ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        t.send_configure();
    }
}

impl SelectionHandler for WlRun {
    type SelectionUserData = ();

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        seat: Seat<Self>,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }

        self.pending_selection = None;

        let Some(source) = source else {
            // A transient Wayland selection removal must not discard the
            // last valid system clipboard contents. The system poll below
            // will replace the cache if the external clipboard is empty.
            return;
        };

        let mime_types = source.mime_types();
        if let Some(mime_type) = CLIP_MIME_TYPES
            .iter()
            .find(|mime| mime_types.iter().any(|offered| offered.as_str() == **mime))
        {
            self.pending_selection = Some((seat, (*mime_type).to_string()));
        }
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        _user_data: &Self::SelectionUserData,
    ) {
        if ty != SelectionTarget::Clipboard
            || !CLIP_MIME_TYPES.iter().any(|mime| mime_type.as_str() == *mime)
        {
            return;
        }

        // Serve the cached selection only. Never poll the system clipboard here:
        // sync_system_clipboard() owns external clipboard synchronization.
        if let Some(text) = self.clipboard_text.as_deref() {
            let mut file = File::from(fd);
            let _ = file.write_all(text.as_bytes());
            let _ = file.flush();
        }
    }
}

impl DataDeviceHandler for WlRun {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
impl ClientDndGrabHandler for WlRun {}
impl ServerDndGrabHandler for WlRun {
    fn send(&mut self, _mime: String, _fd: std::os::fd::OwnedFd, _seat: Seat<Self>) {}
}
impl TabletSeatHandler for WlRun {}

delegate_compositor!(WlRun);
delegate_shm!(WlRun);
delegate_xdg_shell!(WlRun);
delegate_seat!(WlRun);
delegate_output!(WlRun);
delegate_data_device!(WlRun);
delegate_viewporter!(WlRun);
delegate_cursor_shape!(WlRun);
delegate_xdg_decoration!(WlRun);

fn find_xwayland_bin() -> Option<String> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let cand = Path::new(dir).join("Xwayland");
            if cand.is_file() {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
    }
    if let Ok(pref) = std::env::var("PREFIX") {
        let cand = Path::new(&pref).join("bin/Xwayland");
        if cand.is_file() {
            return Some(cand.to_string_lossy().into_owned());
        }
    }
    if Path::new("/usr/bin/Xwayland").is_file() {
        return Some("/usr/bin/Xwayland".into());
    }
    None
}

fn x11_socket_exists(disp: u32, rt: &str) -> bool {
    let name = format!("X{}", disp);
    if Path::new("/tmp/.X11-unix").join(&name).exists() {
        return true;
    }
    if Path::new(rt).join(".X11-unix").join(&name).exists() {
        return true;
    }
    if let Ok(pref) = std::env::var("PREFIX") {
        if Path::new(&pref).join("tmp/.X11-unix").join(&name).exists() {
            return true;
        }
    }
    false
}

fn pick_free_x11_display(rt: &str) -> u32 {
    for d in 10..99 {
        if !x11_socket_exists(d, rt) {
            return d;
        }
    }
    50
}


fn is_terminal_cmd(cmd: &str) -> bool {
    Path::new(cmd)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|n| {
            matches!(
                n.to_ascii_lowercase().as_str(),
                "foot" | "alacritty" | "kitty" | "wezterm" | "xterm" | "urxvt" | "st"
                    | "konsole" | "gnome-terminal" | "xfce4-terminal" | "lxterminal"
                    | "tilix" | "sakura" | "terminator"
            )
        })
        .unwrap_or(false)
}

fn print_applist() {
    let list = scan_graphical_apps_dwc(None);
    if list.is_empty() {
        println!("No graphical apps with icons found.");
        return;
    }

    let name_col_w = list
        .iter()
        .map(|e| e.name.chars().count())
        .max()
        .unwrap_or(10)
        .clamp(10, 36);

    println!("{:<4}  {:<w$}  {}", "#", "APPLICATION", "COMMAND", w = name_col_w);
    println!("{:-<4}  {:-<w$}  {:-<24}", "", "", "", w = name_col_w);
    for (idx, item) in list.iter().enumerate() {
        let disp_name: String = if item.name.chars().count() > name_col_w {
            let mut s: String = item.name.chars().take(name_col_w - 1).collect();
            s.push('…');
            s
        } else {
            item.name.clone()
        };
        println!("{:<4}  {:<w$}  {}", idx + 1, disp_name, item.exec_str, w = name_col_w);
    }
}

const CLIP_MIME_TYPES: &[&str] = &[
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "TEXT",
    "STRING",
];

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = data.len() - i;
    if rem == 1 {
        let n = (data[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push('=');
    }
    out
}

fn find_bin_in_path(name: &str) -> bool {
    let Ok(path_var) = std::env::var("PATH") else {
        return false;
    };
    for dir in path_var.split(':') {
        if dir.is_empty() {
            continue;
        }
        if Path::new(dir).join(name).is_file() {
            return true;
        }
    }
    false
}

fn emit_osc52(text: &str) {
    let in_tmux = std::env::var_os("TMUX").is_some();
    let osc_limit = if in_tmux { 65_536 } else { 262_144 };
    if text.len() > osc_limit {
        return;
    }
    let osc = format!("\x1b]52;c;{}\x07", b64_encode(text.as_bytes()));
    let sequence = if in_tmux {
        format!("\x1bPtmux;{}\x1b\\", osc.replace('\x1b', "\x1b\x1b"))
    } else {
        osc
    };
    let so = std::io::stdout();
    let mut so = so.lock();
    let _ = so.write_all(sequence.as_bytes());
    let _ = so.flush();
}

fn push_clipboard_cmd(text: &str) {
    let is_termux = std::env::var_os("TERMUX_VERSION").is_some();
    let has_wl = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let has_x11 = std::env::var_os("DISPLAY").is_some();

    let mut candidates: Vec<(&str, &[&str])> = Vec::new();
    if is_termux {
        candidates.push(("termux-clipboard-set", &[]));
    }
    if has_wl {
        candidates.push(("wl-copy", &[]));
    }
    if has_x11 {
        candidates.push(("xclip", &["-selection", "clipboard"]));
        candidates.push(("xsel", &["-b", "-i"]));
    }
    if !is_termux {
        candidates.push(("termux-clipboard-set", &[]));
    }

    for (bin, args) in candidates {
        if !find_bin_in_path(bin) {
            continue;
        }
        let Ok(mut child) = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };

        let write_ok = if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).is_ok()
        } else {
            false
        };
        if !write_ok {
            let _ = child.kill();
            let _ = child.wait();
            continue;
        }

        if bin == "wl-copy" {
            let deadline = Instant::now() + Duration::from_millis(120);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return,
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(None) => return,
                }
            }
        } else if let Ok(status) = child.wait() {
            if status.success() {
                return;
            }
        }
    }
}

fn pull_clipboard_from_system() -> Option<String> {
    let is_termux = std::env::var_os("TERMUX_VERSION").is_some();
    let has_wl = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let has_x11 = std::env::var_os("DISPLAY").is_some();

    let mut candidates: Vec<(&str, &[&str])> = Vec::new();
    if is_termux {
        candidates.push(("termux-clipboard-get", &[]));
    }
    if has_wl {
        candidates.push(("wl-paste", &["--no-newline"]));
    }
    if has_x11 {
        candidates.push(("xclip", &["-o", "-selection", "clipboard"]));
        candidates.push(("xsel", &["-b", "-o"]));
    }
    if !is_termux {
        candidates.push(("termux-clipboard-get", &[]));
    }

    for (bin, args) in candidates {
        if !find_bin_in_path(bin) {
            continue;
        }
        if let Ok(out) = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() && !out.stdout.is_empty() {
                if let Ok(s) = String::from_utf8(out.stdout) {
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

fn print_usage() {
    eprintln!(
        "wlrun v0.2.0 — GYROING Wayland Text Graphic Buffer (@gyroing : github)\n\
         \n\
         USAGE:\n\
           wlrun [OPTIONS]                       Open built-in fuzzel-style App Drawer\n\
           wlrun [OPTIONS] [--] <COMMAND> [ARGS...]\n\
         \n\
         RENDER OPTIONS:\n\
           -r, --render <octant|sextant|braille> Sub-pixel glyph format (default: octant)\n\
                                          octant  = 2x4 subpixels (Unicode 16, 256 states)\n\
                                          sextant = 2x3 subpixels (Unicode 13, 64 states)\n\
                                          braille = 2x4 subpixels (Unicode Braille, 256 states)\n\
           -c, --color <24bit|256|16>     Terminal color backend (default: auto-detect)\n\
               --exact                    Use exhaustive optimal clustering (127/31 partitions)\n\
               --scale <1|2>              Logical Wayland scale factor (default: 1)\n\
               --nosplash, --no-splash    Skip the GYROING ASCII startup splash screen\n\
         \n\
         INPUT & LANGUAGE OPTIONS:\n\
           -l, --lang <fa|ar>             Optional second keyboard language (default: English only)\n\
                                          When set, toggle English <-> Second Language with:\n\
                                            Alt+Shift (CSI u), Alt+Space, Alt+\\, or Ctrl+Space\n\
                                          Direct UTF-8 input (phone/host keyboard) always works.\n\
               --hold-ms <MS>             Key hold duration for terminal games (default: 65)\n\
               --timezone <ZONE>          Set timezone (e.g. Asia/Tehran) for drawer & apps\n\
               --calendar <TYPE>          Drawer calendar: gregorian, shamsi, or ghamari\n\
         \n\
         BACKEND & DIAGNOSTIC OPTIONS:\n\
               --x11                      Force app to use X11/XWayland backend\n\
               --no-xwayland              Do not launch Xwayland automatically\n\
               --log <FILE>               Save target app stderr to FILE (default: /tmp/wlrun-<pid>.log)\n\
               -applist, --applist        List graphical apps with icons and exit\n\
           -h, --help                     Show this comprehensive help message\n\
           -V, --version                  Show version information\n\
         \n\
         RUNTIME HOTKEYS:\n\
           Alt+Shift+A                    Toggle App Drawer overlay (fuzzel-style)\n\
           Alt+Shift+N / P                Cycle Next / Previous open window\n\
           Alt+Shift+W                    Close active window\n\
           Alt+Shift+Q  or  Ctrl+]        Open Exit dialog (Confirm / Cancel / Reboot / Power Off)\n\
           Alt+Shift+L / Ctrl+Space       Switch English <-> Second Language (if --lang is set)\n\
           Alt+Shift+C / X / V            Copy / Cut / Paste\n\
           Alt+Shift+R                    Synthetic Right-Click at cursor\n\
         \n\
         ENVIRONMENT VARIABLES:\n\
           WLRUN_RENDER=octant|sextant|braille  Default render format\n\
           WLRUN_COLOR=24bit|256|16       Default color mode\n\
           WLRUN_EXACT=1                  Enable exact clustering by default\n\
           WLRUN_HOLD_MS=65               Default game key hold duration in ms\n\
           WLRUN_TIMEZONE=Asia/Tehran     Default timezone\n\
           WLRUN_CALENDAR=shamsi          Default drawer calendar (gregorian|shamsi|ghamari)\n\
         \n\
         EXAMPLES:\n\
           wlrun chocolate-doom -iwad ~/doom1.wad\n\
           wlrun --render sextant --color 256 chocolate-doom -iwad ~/doom1.wad\n\
           wlrun --lang fa foot\n\
           wlrun --lang fa --exact --no-xwayland firefox\n\
           wlrun --x11 xterm"
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut force_x11 = false;
    let mut no_xwayland = false;
    let mut no_splash = false;
    let mut exact_mode = std::env::var("WLRUN_EXACT").ok().as_deref() == Some("1");
    let mut render_mode = std::env::var("WLRUN_RENDER")
        .ok()
        .and_then(|v| parse_render_mode(&v))
        .unwrap_or(RenderMode::Octant);
    let mut color_override: Option<ColorBackend> = None;
    let mut second_lang: Option<SecondLang> = None;
    let mut timezone: Option<String> = std::env::var("WLRUN_TIMEZONE").ok().filter(|v| !v.trim().is_empty());
    let mut calendar = std::env::var("WLRUN_CALENDAR")
        .ok()
        .and_then(|v| parse_calendar_kind(&v))
        .unwrap_or(CalendarKind::Gregorian);
    let mut scale = 1i32;
    let mut hold_ms = std::env::var("WLRUN_HOLD_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(65)
        .clamp(16, 250);
    let mut log_path: Option<String> = None;

    let mut args = std::env::args().skip(1);
    let mut cmd_args: Vec<String> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "-applist" | "--applist" => {
                print_applist();
                return Ok(());
            }
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("wlrun 0.2.0 (GYROING — wayland text graphic buffer)");
                return Ok(());
            }
            "--x11" => force_x11 = true,
            "--no-xwayland" => no_xwayland = true,
            "--nosplash" | "--no-splash" | "nosplash" => no_splash = true,
            "--exact" => exact_mode = true,
            "-r" | "--render" => {
                if let Some(v) = args.next() {
                    if let Some(m) = parse_render_mode(&v) {
                        render_mode = m;
                    } else {
                        eprintln!("wlrun: unknown render mode '{}' (use octant, sextant, or braille)", v);
                        std::process::exit(2);
                    }
                }
            }
            "-c" | "--color" => {
                if let Some(v) = args.next() {
                    color_override = parse_color_backend(&v);
                }
            }
            "-l" | "--lang" => {
                if let Some(v) = args.next() {
                    if let Some(l) = parse_second_lang(&v) {
                        second_lang = Some(l);
                    } else {
                        eprintln!("wlrun: unsupported second language '{}' (use fa or ar)", v);
                        std::process::exit(2);
                    }
                }
            }
            "--scale" => {
                if let Some(v) = args.next() {
                    scale = v.parse::<i32>().unwrap_or(1).clamp(1, 2);
                }
            }
            "--hold-ms" => {
                if let Some(v) = args.next() {
                    hold_ms = v.parse::<u64>().unwrap_or(65).clamp(16, 250);
                }
            }
            "--log" => {
                if let Some(v) = args.next() {
                    log_path = Some(v);
                }
            }
            "--timezone" | "--tz" => {
                if let Some(v) = args.next() {
                    if !v.trim().is_empty() {
                        timezone = Some(v);
                    }
                }
            }
            "--calendar" | "--cal" => {
                if let Some(v) = args.next() {
                    if let Some(c) = parse_calendar_kind(&v) {
                        calendar = c;
                    } else {
                        eprintln!("wlrun: unknown calendar '{}' (use gregorian, shamsi, or ghamari)", v);
                        std::process::exit(2);
                    }
                }
            }
            "--" => {
                cmd_args.extend(args);
                break;
            }
            _ => {
                cmd_args.push(a);
                cmd_args.extend(args);
                break;
            }
        }
    }

    if let Some(ref tz) = timezone {
        std::env::set_var("TZ", tz);
        extern "C" {
            fn tzset();
        }
        unsafe {
            tzset();
        }
    }

    let drawer_only_mode = cmd_args.is_empty();

    let rt = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| {
        let fallback = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        std::env::set_var("XDG_RUNTIME_DIR", &fallback);
        fallback
    });

    let pid = std::process::id();
    let sock_name = format!("wlrun-{}", pid);
    let sock_path = Path::new(&rt).join(&sock_name);
    let _ = std::fs::remove_file(&sock_path);
    let eff_log = log_path.unwrap_or_else(|| format!("{}/wlrun-{}.log", rt.trim_end_matches('/'), pid));

    let backend = color_override.unwrap_or_else(detect_color_backend);
    let (cols, rows) = term_size();
    let ch = render_mode.cell_h();
    let (w, h) = ((cols * 2).max(16), (rows * ch).max(16));

    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as usize);
        libc::signal(libc::SIGTERM, on_signal as *const () as usize);
        libc::signal(libc::SIGWINCH, on_winch as *const () as usize);
    }

    // ورود به حالت خام ترمینال و نمایش صفحه خوشامدگویی GYROING
    let _term_guard = TermGuard::enter();
    let splash_until = if !no_splash {
        draw_splash(cols, rows, backend);
        Instant::now() + Duration::from_secs(2)
    } else {
        Instant::now()
    };

    let display: Display<WlRun> = Display::new()?;
    let dh = display.handle();

    let mut seat_state = SeatState::new();
    let mut seat = seat_state.new_wl_seat(&dh, "wlrun-seat");
    seat.add_keyboard(Default::default(), 0, 0)?;
    seat.add_pointer();

    let output = Output::new(
        "wlrun-0".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "GYROING".into(),
            model: render_mode.name().into(),
        },
    );
    let mode = OutMode {
        size: (w, h).into(),
        refresh: 60_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Integer(scale)),
        None,
    );
    output.set_preferred(mode);
    output.create_global::<WlRun>(&dh);

    let (clipboard_tx, clipboard_rx) = mpsc::channel::<ClipboardMsg>();
    let (sys_push_tx, sys_push_rx) = mpsc::channel::<String>();

    // ترد پس‌زمینه برای ارسال غیرمسدودکننده به ابزار کلیپ‌بورد سیستم
    std::thread::spawn(move || {
        while let Ok(mut text) = sys_push_rx.recv() {
            while let Ok(newer) = sys_push_rx.try_recv() {
                text = newer;
            }
            push_clipboard_cmd(&text);
        }
    });

    // ترد پس‌زمینه برای پایش دوره‌ای کلیپ‌بورد سیستم (بدون قفل کردن event_loop)
    let poll_tx = clipboard_tx.clone();
    std::thread::spawn(move || {
        let mut last_seen: Option<String> = None;
        while !QUIT.load(Ordering::Relaxed) {
            if let Some(txt) = pull_clipboard_from_system() {
                if last_seen.as_deref() != Some(txt.as_str()) {
                    last_seen = Some(txt.clone());
                    let _ = poll_tx.send(ClipboardMsg::FromSystem(txt));
                }
            }
            for _ in 0..12 {
                if QUIT.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });

    let is_terminal_app = cmd_args.first().map(|c| is_terminal_cmd(c)).unwrap_or(false);

    let mut state = WlRun {
        dh: dh.clone(),
        compositor_state: CompositorState::new::<WlRun>(&dh),
        shm_state: ShmState::new::<WlRun>(&dh, vec![]),
        xdg_state: XdgShellState::new::<WlRun>(&dh),
        seat_state,
        data_device_state: DataDeviceState::new::<WlRun>(&dh),
        clipboard_text: None,
        pending_selection: None,
        clipboard_tx,
        clipboard_rx,
        sys_push_tx,
        viewporter_state: ViewporterState::new::<WlRun>(&dh),
        output_manager_state: OutputManagerState::new_with_xdg_output::<WlRun>(&dh),
        xdg_decoration_state: XdgDecorationState::new::<WlRun>(&dh),
        cursor_shape_state: CursorShapeManagerState::new::<WlRun>(&dh),
        seat,
        output,
        toplevels: Vec::new(),
        popups: Vec::new(),
        xwayland_id: None,
        tex: HashMap::new(),
        frame_cbs: Vec::new(),
        w,
        h,
        scale,
        active_src_w: w / scale,
        active_src_h: h / scale,
        frame: vec![0u8; (w * h * 4) as usize],
        has_presented: false,
        dirty: false,
        t0: Instant::now(),
        mouse: None,
        mouse_button: None,
        esc_pending_at: None,
        pending_button_release: None,
        cursor_kind: 0,
        utf8_buf: Vec::new(),
        pending_releases: Vec::new(),
        hold_ms,
        second_lang,
        lang_active: false,
        is_terminal_app,
        render_mode,
        backend,
        exact_mode,
        last_fg: ActiveColor::None,
        last_bg: ActiveColor::None,
        last_cells: vec![[u64::MAX; 4]; (cols * rows) as usize],
        out_buf: Vec::with_capacity(1 << 16),
        band_bufs: Vec::new(),
        render_pool: RenderPool::new(),
        stdout_writer: StdoutWriter::new(),
        row_hashes: vec![0u64; rows as usize],
        new_row_hashes: vec![0u64; rows as usize],
        prev_cursor: None,
        damage_y0: i32::MAX,
        damage_y1: 0,
        damage_full: true,
        full_redraw: true,
        drawer: DrawerState::new(),
        exit_dialog: ExitDialogState::new(),
        text_engine: None,
        calendar,
        drawer_only_mode,
        launched_children: Vec::new(),
        sock_name: sock_name.clone(),
        rt_dir: rt.clone(),
        x11_display: None,
        force_x11,
        eff_log: eff_log.clone(),
    };

    if let Some(kb) = state.seat.get_keyboard() {
        if let Err(e) = kb.set_keymap_from_string(&mut state, input::KEYMAP_US_FA.to_string()) {
            let _ = std::fs::write(&eff_log, format!("wlrun: keymap load failed: {:?}\n", e));
        }
    }

    let mut event_loop: EventLoop<WlRun> = EventLoop::try_new()?;
    let socket = ListeningSocketSource::with_name(&sock_name)?;
    event_loop.handle().insert_source(socket, |stream, _, st| {
        let _ = st.dh.insert_client(stream, Arc::new(ClientState::default()));
    })?;
    event_loop.handle().insert_source(
        Generic::new(display, Interest::READ, PollMode::Level),
        |_, display, st| {
            unsafe { display.get_mut().dispatch_clients(st).unwrap() };
            Ok(PostAction::Continue)
        },
    )?;

    // راه‌اندازی خودکار XWayland در صورت وجود
    let mut xwayland_child: Option<Child> = None;
    let mut x11_display: Option<String> = None;
    if !no_xwayland {
        if let Some(xw_bin) = find_xwayland_bin() {
            let disp_num = pick_free_x11_display(&rt);
            let disp_str = format!(":{}", disp_num);
            let geom = format!("{}x{}", (w / scale).max(64), (h / scale).max(64));
            if let Ok(ch_proc) = Command::new(&xw_bin)
                .args([&disp_str, "-ac", "-noreset", "-geometry", &geom])
                .env("WAYLAND_DISPLAY", &sock_name)
                .env("XDG_RUNTIME_DIR", &rt)
                .env("LIBGL_ALWAYS_SOFTWARE", "1")
                .env("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe")
                .env("GALLIUM_DRIVER", "llvmpipe")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                xwayland_child = Some(ch_proc);
                x11_display = Some(disp_str);
                let deadline = Instant::now() + Duration::from_millis(1200);
                while Instant::now() < deadline {
                    let _ = event_loop.dispatch(Some(Duration::from_millis(10)), &mut state);
                    state.process_pending_selection();
                    state.sync_system_clipboard();
                    let _ = state.dh.flush_clients();
                    if x11_socket_exists(disp_num, &rt) && !state.toplevels.is_empty() {
                        break;
                    }
                }
                if let Some(t) = state.toplevels.first() {
                    state.xwayland_id = Some(t.wl_surface().id());
                }
            }
        }
    }

    event_loop.handle().insert_source(
        Generic::new(std::io::stdin(), Interest::READ, PollMode::Level),
        |_, _, st| {
            let mut buf = [0u8; 4096];
            let n = unsafe { libc::read(0, buf.as_mut_ptr() as *mut _, buf.len()) };
            if n > 0 {
                st.handle_input(&buf[..n as usize]);
            } else if n == 0 {
                QUIT.store(true, Ordering::SeqCst);
            }
            Ok(PostAction::Continue)
        },
    )?;

    state.x11_display = x11_display.clone();

    let mut primary_child: Option<Child> = None;
    if drawer_only_mode {
        state.drawer.open_drawer(state.second_lang);
        state.dirty = true;
    } else {
        let log_stdio = File::create(&eff_log)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null());

        let mut cmd = Command::new(&cmd_args[0]);
        if cmd_args.len() > 1 {
            cmd.args(&cmd_args[1..]);
        }
        cmd.env("WAYLAND_DISPLAY", &sock_name)
            .env("XDG_RUNTIME_DIR", &rt)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe")
            .env("GALLIUM_DRIVER", "llvmpipe")
            .env("EGL_PLATFORM", "wayland")
            .env("SDL_RENDER_DRIVER", "software")
            .env("GSK_RENDERER", "cairo")
            .env("MOZ_WEBRENDER", "0")
            .env("MOZ_ACCELERATED", "0")
            .env("MOZ_DISABLE_CONTENT_SANDBOX", "1")
            .env("MOZ_DISABLE_RDD_SANDBOX", "1")
            .env("_JAVA_AWT_WM_NONREPARENTING", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log_stdio);

        if let Some(ref disp) = x11_display {
            cmd.env("DISPLAY", disp);
        } else {
            cmd.env_remove("DISPLAY");
        }

        if force_x11 && x11_display.is_some() {
            cmd.env("SDL_VIDEODRIVER", "x11")
                .env("GDK_BACKEND", "x11")
                .env("QT_QPA_PLATFORM", "xcb")
                .env("OZONE_PLATFORM", "x11")
                .env("WINIT_UNIX_BACKEND", "x11");
        } else {
            cmd.env("SDL_VIDEODRIVER", "wayland")
                .env("GDK_BACKEND", "wayland")
                .env("QT_QPA_PLATFORM", "wayland")
                .env("MOZ_ENABLE_WAYLAND", "1")
                .env("OZONE_PLATFORM", "wayland")
                .env("WINIT_UNIX_BACKEND", "wayland");
        }

        primary_child = Some(cmd.spawn()?);
    }

    let mut exit_code = 0i32;
    let mut last_present = Instant::now() - Duration::from_secs(1);
    let mut last_resize = Instant::now();
    let mut last_clock_check = Instant::now();
    let mut last_clock_min = current_clock_minute();

    while !QUIT.load(Ordering::SeqCst) {
        let _ = event_loop.dispatch(Some(Duration::from_millis(8)), &mut state);
        state.process_pending_selection();
        state.sync_system_clipboard();
        state.flush_pending_releases();
        state.reap_children();
        if RESIZED.swap(false, Ordering::SeqCst)
            || last_resize.elapsed() >= Duration::from_millis(200)
        {
            last_resize = Instant::now();
            state.handle_resize();
        }
        if state.drawer.open && last_clock_check.elapsed() >= Duration::from_secs(1) {
            last_clock_check = Instant::now();
            let cur_min = current_clock_minute();
            if cur_min != last_clock_min {
                last_clock_min = cur_min;
                state.drawer.dirty = true;
                state.dirty = true;
            }
        }
        if state.dirty
            && Instant::now() >= splash_until
            && last_present.elapsed() >= Duration::from_millis(16)
        {
            state.dirty = false;
            if state.render_frame() {
                last_present = Instant::now();
                state.flush_frame_callbacks();
            }
        } else if !state.dirty && last_present.elapsed() >= Duration::from_millis(16) {
            state.flush_frame_callbacks();
        }
        if let Some(ref mut ch) = primary_child {
            if let Ok(Some(status)) = ch.try_wait() {
                exit_code = status.code().unwrap_or(0);
                primary_child = None;
                if !state.has_real_windows()
                    && state.launched_children.is_empty()
                    && !state.drawer.open
                    && !state.exit_dialog.open
                {
                    break;
                }
            }
        } else if !drawer_only_mode
            && !state.has_real_windows()
            && state.launched_children.is_empty()
            && !state.drawer.open
            && !state.exit_dialog.open
        {
            break;
        }
        let _ = state.dh.flush_clients();
    }

    if let Some(mut ch) = primary_child {
        let _ = ch.kill();
        let _ = ch.wait();
    }
    for mut ch in state.launched_children.drain(..) {
        let _ = ch.kill();
        let _ = ch.wait();
    }
    if let Some(mut xw) = xwayland_child {
        let _ = xw.kill();
        let _ = xw.wait();
    }
    let _ = std::fs::remove_file(&sock_path);
    drop(_term_guard);

    if exit_code != 0 || !state.has_presented {
        if let Ok(log_txt) = std::fs::read_to_string(&eff_log) {
            let trimmed = log_txt.trim();
            if !trimmed.is_empty() {
                eprintln!("--- wlrun app stderr ({}) ---", eff_log);
                for line in trimmed.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev() {
                    eprintln!("{}", line);
                }
            }
        }
    }
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
    Ok(())
}

//! The embed API's wasm glue (`docs/design/sim-embed-api.md` §2, §3 "From `JsValue` to `Val`",
//! §4, §6; EMB1-T2). The page talks to its host only by `postMessage`.
//!
//! The listener cannot hold `&mut CalcSimApp` while egui runs a frame, so it works in this order
//! and hands the frame a queue ([`EmbedInbox`]): origin and `event.source` (1), the top-level
//! `plisp` property (1a), the plain-data mapping with its limits (2, 3; step 4, duplicate keys,
//! cannot occur in a JS object), then `parse`. The inbox keeps at most `EMBED_IN_MAX` messages.
//! The frame drains the inbox (`CalcSimApp::frame_ui`), and [`EmbedWebApp`] posts what the frame
//! produced.
use crate::CalcSimApp;
use crate::app::{EmbedIn, EmbedInbox};
use crate::embed::{
    MAX_VAL_DEPTH, MAX_VAL_NODES, MAX_VAL_STRING_BYTES, SimMsg, Val, classify_mapped,
    origin_allowed,
};
use eframe::egui;
use js_sys::{Array, JsString, Object, Reflect};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

/// The host's origin: set once, never changed (design §6 "One host origin").
pub type HostOrigin = Rc<RefCell<Option<String>>>;

/// The ids of `snapshot` requests waiting for the next painted frame (WS-CL-20). A request is
/// answered here, in the glue, because only the page can read the canvas.
pub type Snapshots = Rc<RefCell<Vec<f64>>>;
/// At most this many `snapshot` requests wait; more are dropped with no reply.
const SNAPSHOTS_MAX: usize = 4;

/// The page's query parameters (`index.html?embed=1&keys=0&host=<origin>`).
#[derive(Debug, Clone, Default)]
pub struct Params {
    /// `embed=1`: run as the embed.
    pub embed: bool,
    /// `keys=0` hides the drawn keypad and wheel (the host draws its own).
    pub keys: bool,
    /// `host=<origin>`, kept only when it passes the allow-list (it never adds one).
    pub host: Option<String>,
    /// `wheelclip=<0..0.6>`: how much of the face-on wheel hides behind the face's edge, for
    /// comparing looks (WHL1's gallery). The plain web sim only; the default is `WHEEL_CLIP`.
    pub wheel_clip: Option<f32>,
    /// `theme=<id>`: the site theme, read before the first paint (embed API minor 4,
    /// `docs/design/web-growth-1.md` §1). Kept as given; a missing or unknown id is the default
    /// (`theme::from_param`).
    pub theme: Option<String>,
    /// `sound=1`: the embed starts with sound on (minor 9); it starts muted otherwise.
    pub sound: bool,
    /// `view=face|screen`: what the embed draws; missing or unknown is `auto` (design §2 "View").
    pub view: crate::app::EmbedView,
    /// `wheelHints=show|hide|auto` (minor 12); missing or unknown is `auto`.
    pub wheel_hints: crate::app::WheelHints,
    /// `screen=panel`: draw the panel's own logical screen (the Sharp's 200 x 120), the sims' switch
    /// until SCR1-T9 makes it the default (SCR1-T6). Anything else is the frame the code draws.
    pub logical_screen: bool,
    /// `panel=<id>` (or `panel=fstn`): the panel to draw, from panel.json; `fstn` is the case-study
    /// unit's 128 x 64 FSTN with its lag and blur (CADR-0210). Absent: the calc's panel.
    pub panel: Option<String>,
    /// `book=sample`: open the sample book in Reader (the plain web sim; PLI-360).
    pub book: Option<String>,
}

/// Read the page's query string.
pub fn params() -> Params {
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    let Ok(q) = web_sys::UrlSearchParams::new_with_str(&search) else {
        return Params {
            keys: true,
            ..Params::default()
        };
    };
    Params {
        embed: q.get("embed").as_deref() == Some("1"),
        keys: q.get("keys").as_deref() != Some("0"),
        host: q.get("host").filter(|h| origin_allowed(h)),
        wheel_clip: q.get("wheelclip").and_then(|s| s.parse::<f32>().ok()),
        theme: q.get("theme"),
        sound: q.get("sound").as_deref() == Some("1"),
        view: crate::app::EmbedView::from_param(q.get("view").as_deref()),
        wheel_hints: q
            .get("wheelHints")
            .and_then(|s| crate::app::WheelHints::by_id(&s))
            .unwrap_or_default(),
        logical_screen: q.get("screen").as_deref() == Some("panel"),
        panel: q.get("panel"),
        book: q.get("book"),
    }
}

/// Map a `JsValue` to a `Val` (design §3 "From `JsValue` to `Val`", steps 2 and 3): only plain
/// objects (prototype `Object.prototype` or `null`), arrays, strings, numbers, booleans and
/// `null`; stop at the first limit (depth, values, string bytes). A cycle hits the depth limit.
pub fn js_to_val(v: &JsValue) -> Result<Val, String> {
    let object_proto: JsValue = Object::get_prototype_of(&Object::new()).into();
    let mut nodes = 0;
    walk(v, 1, &mut nodes, &object_proto)
}

fn too_long(s: &JsString) -> bool {
    // UTF-16 units: a string of N units has at least N UTF-8 bytes, so this check never lets an
    // over-limit string through, and it stops a huge one before it is copied.
    s.length() as usize > MAX_VAL_STRING_BYTES
}

fn walk(
    v: &JsValue,
    depth: usize,
    nodes: &mut usize,
    object_proto: &JsValue,
) -> Result<Val, String> {
    if depth > MAX_VAL_DEPTH {
        return Err(format!("nested deeper than {MAX_VAL_DEPTH}"));
    }
    *nodes += 1;
    if *nodes > MAX_VAL_NODES {
        return Err(format!("more than {MAX_VAL_NODES} values"));
    }
    if v.is_null() {
        return Ok(Val::Null);
    }
    if let Some(b) = v.as_bool() {
        return Ok(Val::Bool(b));
    }
    if let Some(n) = v.as_f64() {
        return Ok(Val::Num(n));
    }
    if v.is_string() {
        let js: JsString = v.clone().unchecked_into();
        if too_long(&js) {
            return Err(format!("a string over {MAX_VAL_STRING_BYTES} bytes"));
        }
        let s = String::from(js);
        if s.len() > MAX_VAL_STRING_BYTES {
            return Err(format!("a string over {MAX_VAL_STRING_BYTES} bytes"));
        }
        return Ok(Val::Str(s));
    }
    if Array::is_array(v) {
        let a: &Array = v.unchecked_ref();
        let len = a.length() as usize;
        // Every element is a value of its own: refuse before walking a huge array.
        if *nodes + len > MAX_VAL_NODES {
            return Err(format!("more than {MAX_VAL_NODES} values"));
        }
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(walk(&a.get(i as u32), depth + 1, nodes, object_proto)?);
        }
        return Ok(Val::List(out));
    }
    if v.is_object() {
        // Plain objects only: a Map, Set, Date, ArrayBuffer, typed array or class instance has
        // another prototype. (`typeof` of a function is "function", so it is not an object here.)
        let proto: JsValue = Object::get_prototype_of(v).into();
        if !(proto.is_null() || Object::is(&proto, object_proto)) {
            return Err("only plain data: not a Map, Set, Date, buffer or class instance".into());
        }
        let o: &Object = v.unchecked_ref();
        let keys = Object::keys(o);
        let len = keys.length() as usize;
        if *nodes + len > MAX_VAL_NODES {
            return Err(format!("more than {MAX_VAL_NODES} values"));
        }
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let k = keys.get(i as u32);
            let ks: JsString = k.clone().unchecked_into();
            if too_long(&ks) {
                return Err(format!("a key over {MAX_VAL_STRING_BYTES} bytes"));
            }
            let key = String::from(ks);
            if key.len() > MAX_VAL_STRING_BYTES {
                return Err(format!("a key over {MAX_VAL_STRING_BYTES} bytes"));
            }
            let value =
                Reflect::get(v, &k).map_err(|_| "a property could not be read".to_string())?;
            out.push((key, walk(&value, depth + 1, nodes, object_proto)?));
        }
        return Ok(Val::Map(out));
    }
    Err("only plain data: not undefined, a function, a symbol or a bigint".into())
}

/// A `Val` as a plain JS value, for `postMessage`.
pub fn val_to_js(v: &Val) -> JsValue {
    match v {
        Val::Null => JsValue::NULL,
        Val::Bool(b) => JsValue::from_bool(*b),
        Val::Num(n) => JsValue::from_f64(*n),
        Val::Str(s) => JsValue::from_str(s),
        Val::List(l) => l.iter().map(val_to_js).collect::<Array>().into(),
        Val::Map(m) => {
            let o = Object::new();
            for (k, x) in m {
                let _ = Reflect::set(&o, &JsValue::from_str(k), &val_to_js(x));
            }
            o.into()
        }
    }
}

/// The parent window, or `None` when this page is not framed (its parent is itself: nothing to
/// talk to, and posting to itself would feed the listener its own output).
fn framing_parent() -> Option<web_sys::Window> {
    let win = web_sys::window()?;
    let parent = win.parent().ok().flatten()?;
    let (a, b): (&JsValue, &JsValue) = (&win, &parent);
    if Object::is(a, b) { None } else { Some(parent) }
}

/// Post `msgs` to the parent, to `host` only (never `"*"`). A `ready` says `snapshot: true`: this
/// web glue answers `snapshot` (WS-CL-20; a host detects it by the field).
pub fn post(host: &str, msgs: Vec<SimMsg>) {
    let Some(parent) = framing_parent() else {
        return;
    };
    for m in msgs {
        let js = val_to_js(&m.to_val());
        if matches!(m, SimMsg::Ready { .. }) {
            let _ = Reflect::set(&js, &JsValue::from_str("snapshot"), &JsValue::TRUE);
        }
        let _ = parent.post_message(&js, host);
    }
}

/// Answers each waiting `snapshot` with the canvas as a PNG data URL. Called from `ui`: the
/// microtask runs after this frame is painted and before the browser presents it, while the
/// WebGL drawing buffer still holds the picture.
fn answer_snapshots(host: &str, ids: Vec<f64>) {
    let host = host.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        let png = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("calc_canvas"))
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .and_then(|c| c.to_data_url_with_type("image/png").ok());
        let Some(parent) = framing_parent() else {
            return;
        };
        for id in ids {
            let o = Object::new();
            let set = |k: &str, v: &JsValue| {
                let _ = Reflect::set(&o, &JsValue::from_str(k), v);
            };
            set("plisp", &JsValue::from_str("embed"));
            set("v", &JsValue::from_f64(crate::embed::EMBED_API as f64));
            set("id", &JsValue::from_f64(id));
            match &png {
                Some(url) => {
                    set("type", &JsValue::from_str("snapshot"));
                    set("png", &JsValue::from_str(url));
                }
                None => {
                    set("type", &JsValue::from_str("error"));
                    set("code", &JsValue::from_str("unsupported"));
                    set(
                        "message",
                        &JsValue::from_str("the picture could not be read"),
                    );
                }
            }
            let _ = parent.post_message(&o, &host);
        }
    });
}

/// The top-level `id`, if it is a finite number, so a refusal can echo it.
fn top_id(data: &JsValue) -> Option<f64> {
    Reflect::get(data, &JsValue::from_str("id"))
        .ok()
        .and_then(|x| x.as_f64())
        .filter(|n| n.is_finite())
}

/// Install the `message` listener. `host` is set here, once; `inbox` is read by the frame.
pub fn install(ctx: &egui::Context, inbox: EmbedInbox, host: HostOrigin, snapshots: Snapshots) {
    let ctx = ctx.clone();
    let on_message = move |ev: web_sys::MessageEvent| {
        // (1) the origin passes the allow-list and the sender is the parent: else drop, before any
        // mapping and with no reply.
        let origin = ev.origin();
        if !origin_allowed(&origin) {
            return;
        }
        let Some(parent) = framing_parent() else {
            return;
        };
        let Some(source) = ev.source() else {
            return;
        };
        let parent_js: &JsValue = &parent;
        if !Object::is(&source, parent_js) {
            return;
        }
        // (1a) one plain property read: anything that is not `plisp: "embed"` is ignored, whatever
        // its size or shape.
        let data = ev.data();
        if !data.is_object() {
            return;
        }
        match Reflect::get(&data, &JsValue::from_str("plisp")) {
            Ok(p) if p.as_string().as_deref() == Some("embed") => {}
            _ => return,
        }
        // `hostOrigin`: the first message from the parent with an allowed origin, accepted or
        // refused; a later one from another origin is ignored.
        {
            let mut h = host.borrow_mut();
            let first = match h.as_deref() {
                None => true,
                Some(set) if set == origin => false,
                Some(_) => return,
            };
            // The inbox is bounded: a message that finds it full is dropped with no reply, and
            // before any mapping, so no `Attach` and no `hostOrigin` either.
            if !inbox.borrow_mut().admit(if first { 2 } else { 1 }) {
                return;
            }
            if first {
                *h = Some(origin);
                inbox.borrow_mut().push_back(EmbedIn::Attach);
            }
        }
        // `snapshot` (WS-CL-20) is the glue's own: only the page can read the canvas. It needs an
        // id; it is answered after the next painted frame (`answer_snapshots`).
        if Reflect::get(&data, &JsValue::from_str("type"))
            .ok()
            .and_then(|t| t.as_string())
            .as_deref()
            == Some("snapshot")
        {
            if let Some(id) = top_id(&data) {
                let mut q = snapshots.borrow_mut();
                if q.len() < SNAPSHOTS_MAX {
                    q.push(id);
                }
            }
            ctx.request_repaint();
            return;
        }
        // (2), (3): map (§3 "From `JsValue` to `Val`"); then `parse`. A refusal is an `error`
        // reply, first in the next frame.
        // The choice after mapping is `classify_mapped`, a pure function the host tests cover.
        let item = match classify_mapped(js_to_val(&data), top_id(&data)) {
            Ok(env) => EmbedIn::Msg(env),
            Err(r) => EmbedIn::Refuse(r),
        };
        inbox.borrow_mut().push_back(item);
        ctx.request_repaint();
    };
    let closure = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(on_message);
    if let Some(win) = web_sys::window() {
        let _ = win.add_event_listener_with_callback("message", closure.as_ref().unchecked_ref());
    }
    closure.forget();
}

/// `CalcSimApp` in embed mode, plus the posting of each frame's output.
pub struct EmbedWebApp {
    app: CalcSimApp,
    host: HostOrigin,
    snapshots: Snapshots,
}

impl EmbedWebApp {
    /// Start the embed: the app without storage, the listener, and, with an allowed `?host=`, the
    /// host known at once (`embed_attach`, then the unasked `ready`).
    pub fn start(ctx: &egui::Context, params: &Params) -> Self {
        let mut app = CalcSimApp::new_embed(params.keys);
        app.set_logical_screen(params.logical_screen);
        if let Some(id) = params.panel.as_deref() {
            app.set_panel_param(id);
        }
        // Before the first frame, so the first paint is in the page's theme (no flash).
        app.set_theme(crate::theme::from_param(params.theme.as_deref()));
        app.set_embed_view(params.view);
        app.start_wheel_hints(params.wheel_hints);
        app.set_sound(params.sound);
        // `?book=sample`: Reader with the sample book in the menu, to try a book on a phone (PLI-360).
        if let Some(b) = params.book.as_deref() {
            let _ = app.load_book_arg(b);
        }
        let host: HostOrigin = Rc::new(RefCell::new(params.host.clone()));
        let inbox = app.embed_inbox();
        if params.host.is_some() {
            let mut q = inbox.borrow_mut();
            q.push_back(EmbedIn::Attach);
            q.push_back(EmbedIn::TakeReady);
        }
        let snapshots: Snapshots = Rc::new(RefCell::new(Vec::new()));
        install(ctx, inbox, host.clone(), snapshots.clone());
        EmbedWebApp {
            app,
            host,
            snapshots,
        }
    }
}

impl eframe::App for EmbedWebApp {
    // Without this, eframe clears to its own near-black and the page cannot show through.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.frame_ui(ui);
        let out = self.app.take_embed_out();
        // Nothing is posted before `hostOrigin` is set, and what was dropped is not sent later.
        if let Some(host) = self.host.borrow().as_deref() {
            post(host, out);
            let ids = std::mem::take(&mut *self.snapshots.borrow_mut());
            if !ids.is_empty() {
                answer_snapshots(host, ids);
            }
        }
    }
}

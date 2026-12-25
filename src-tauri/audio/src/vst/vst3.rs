//! VST3 plugins.
#![allow(non_snake_case)]

use super::window::fit;
use super::{Failure, Instance, Processor};
use crate::dsp::{Frame, BLOCK, RATE};
use rtrb::{Consumer, Producer, RingBuffer};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use vst3::Steinberg::Vst::{
    BusDirections_::*, BusInfo, IAttributeList, IAttributeListTrait, IAttributeList_::AttrID, IAudioProcessor, IAudioProcessorTrait,
    IComponent, IComponentHandler, IComponentHandler2, IComponentHandler2Trait, IComponentHandlerTrait, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IHostApplication, IHostApplicationTrait, IMessage, IMessageTrait,
    IParamValueQueue, IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, MediaTypes_::*, *,
};
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};
use windows::core::s;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows_core::HSTRING;

const STEREO: SpeakerArrangement = 3;
/// Knobs that can move within one block. The rest wait for the next one.
const MOVES: usize = 64;

unsafe fn iid(p: *const TUID) -> [u8; 16] {
    (*p).map(|c| c as u8)
}

// What a plugin can ask of us.

struct Host;
impl Class for Host {
    type Interfaces = (IHostApplication,);
}
impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        (*name).fill(0);
        for (to, c) in (*name).iter_mut().zip("Bareline".encode_utf16()) {
            *to = c;
        }
        kResultOk
    }
    /// The two halves of a plugin send each other messages, which we provide.
    unsafe fn createInstance(&self, cid: *mut TUID, _: *mut TUID, obj: *mut *mut c_void) -> tresult {
        let made = match iid(cid) {
            IMessage::IID => ComWrapper::new(Message::default()).to_com_ptr::<IMessage>().map(|p| p.into_raw() as *mut c_void),
            IAttributeList::IID => ComWrapper::new(Attributes::default()).to_com_ptr::<IAttributeList>().map(|p| p.into_raw() as *mut c_void),
            _ => None,
        };
        *obj = made.unwrap_or(null_mut());
        if made.is_some() { kResultOk } else { kNoInterface }
    }
}

struct Message {
    id: RefCell<CString>,
    attributes: ComPtr<IAttributeList>,
}
impl Default for Message {
    fn default() -> Self {
        let attributes = ComWrapper::new(Attributes::default()).to_com_ptr().expect("is one");
        Self { id: RefCell::default(), attributes }
    }
}
impl Class for Message {
    type Interfaces = (IMessage,);
}
impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        *self.id.borrow_mut() = if id.is_null() { CString::default() } else { CStr::from_ptr(id).to_owned() };
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

enum Value {
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Bytes(Box<[u8]>),
}

#[derive(Default)]
struct Attributes(RefCell<HashMap<CString, Value>>);
impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}
impl Attributes {
    unsafe fn put(&self, id: AttrID, v: Value) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0.borrow_mut().insert(CStr::from_ptr(id).to_owned(), v);
        kResultOk
    }
    unsafe fn get(&self, id: AttrID, f: impl FnOnce(&Value) -> bool) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        if self.0.borrow().get(CStr::from_ptr(id)).is_some_and(f) { kResultOk } else { kResultFalse }
    }
}
impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        self.put(id, Value::Int(value))
    }
    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        self.get(id, |v| if let Value::Int(i) = v { *value = *i; true } else { false })
    }
    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        self.put(id, Value::Float(value))
    }
    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        self.get(id, |v| if let Value::Float(f) = v { *value = *f; true } else { false })
    }
    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        let mut text = Vec::new();
        let mut at = string;
        while !at.is_null() && *at != 0 {
            text.push(*at);
            at = at.add(1);
        }
        self.put(id, Value::Text(text))
    }
    unsafe fn getString(&self, id: AttrID, string: *mut TChar, size: uint32) -> tresult {
        self.get(id, |v| {
            let Value::Text(t) = v else { return false };
            let room = size as usize / 2;
            if room == 0 {
                return false;
            }
            let n = t.len().min(room - 1);
            std::ptr::copy_nonoverlapping(t.as_ptr(), string, n);
            *string.add(n) = 0;
            true
        })
    }
    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
        let bytes = if data.is_null() { &[][..] } else { std::slice::from_raw_parts(data as *const u8, size as usize) };
        self.put(id, Value::Bytes(bytes.into()))
    }
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        self.get(id, |v| {
            let Value::Bytes(b) = v else { return false };
            *data = b.as_ptr() as *const c_void;
            *size = b.len() as u32;
            true
        })
    }
}

#[derive(Default)]
struct Stream {
    data: RefCell<Vec<u8>>,
    at: Cell<usize>,
}
impl Class for Stream {
    type Interfaces = (IBStream,);
}
impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, bytes: int32, done: *mut int32) -> tresult {
        let data = self.data.borrow();
        let from = self.at.get().min(data.len());
        let n = (bytes.max(0) as usize).min(data.len() - from);
        std::ptr::copy_nonoverlapping(data.as_ptr().add(from), buffer as *mut u8, n);
        self.at.set(from + n);
        if !done.is_null() {
            *done = n as i32;
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, bytes: int32, done: *mut int32) -> tresult {
        let n = bytes.max(0) as usize;
        let mut data = self.data.borrow_mut();
        let from = self.at.get();
        if data.len() < from + n {
            data.resize(from + n, 0);
        }
        std::ptr::copy_nonoverlapping(buffer as *const u8, data.as_mut_ptr().add(from), n);
        self.at.set(from + n);
        if !done.is_null() {
            *done = n as i32;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let base = match mode {
            0 => 0,
            1 => self.at.get() as i64,
            2 => self.data.borrow().len() as i64,
            _ => return kInvalidArgument,
        };
        // Far past anything real means a broken plugin.
        let to = (base + pos).clamp(0, 1 << 30);
        self.at.set(to as usize);
        if !result.is_null() {
            *result = to;
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = self.at.get() as i64;
        kResultOk
    }
}

fn stream(data: &[u8]) -> (ComWrapper<Stream>, ComPtr<IBStream>) {
    let s = ComWrapper::new(Stream { data: RefCell::new(data.to_vec()), at: Cell::new(0) });
    let p = s.to_com_ptr().expect("is one");
    (s, p)
}

/// Hears about knobs moving in the plugin's window.
struct Handler {
    moves: Mutex<Producer<(u32, f64)>>,
    dirty: AtomicBool,
}
impl Class for Handler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if let Ok(mut tx) = self.moves.lock() {
            let _ = tx.push((id, value));
        }
        self.dirty.store(true, Relaxed);
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, _: int32) -> tresult {
        // Delay or names changed; neither matters to us.
        self.dirty.store(true, Relaxed);
        kResultOk
    }
}
impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, _: TBool) -> tresult {
        self.dirty.store(true, Relaxed);
        kResultOk
    }
    unsafe fn requestOpenEditor(&self, _: FIDString) -> tresult {
        kNotImplemented
    }
    unsafe fn startGroupEdit(&self) -> tresult {
        kResultOk
    }
    unsafe fn finishGroupEdit(&self) -> tresult {
        kResultOk
    }
}

/// Lets a plugin change the size of its window.
struct FrameOf(HWND);
impl Class for FrameOf {
    type Interfaces = (IPlugFrame,);
}
impl IPlugFrameTrait for FrameOf {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let (Some(view), Some(r)) = (vst3::ComRef::from_raw(view), size.as_mut()) else { return kInvalidArgument };
        fit(self.0, r.right - r.left, r.bottom - r.top);
        view.onSize(r)
    }
}

// Knob movements, in the shape plugins want them.

#[derive(Default)]
struct Queue {
    id: Cell<u32>,
    value: Cell<f64>,
}
impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}
impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> int32 {
        1
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        if index != 0 || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        *offset = 0;
        *value = self.value.get();
        kResultOk
    }
    /// Only the last value counts.
    unsafe fn addPoint(&self, _: int32, value: ParamValue, index: *mut int32) -> tresult {
        self.value.set(value);
        if !index.is_null() {
            *index = 0;
        }
        kResultOk
    }
}

struct Changes {
    count: Cell<usize>,
    /// Made up front, because the audio thread must not allocate.
    queues: Vec<(ComWrapper<Queue>, ComPtr<IParamValueQueue>)>,
}
impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}
impl Changes {
    fn new() -> Self {
        let one = || {
            let q = ComWrapper::new(Queue::default());
            let p = q.to_com_ptr().expect("is one");
            (q, p)
        };
        Self { count: Cell::new(0), queues: (0..MOVES).map(|_| one()).collect() }
    }
    fn find(&self, id: u32) -> Option<usize> {
        let n = self.count.get();
        let at = self.queues[..n].iter().position(|q| q.0.id.get() == id);
        at.or_else(|| {
            let (q, _) = self.queues.get(n)?;
            q.id.set(id);
            q.value.set(0.0);
            self.count.set(n + 1);
            Some(n)
        })
    }
}
impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.count.get() as i32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        self.queues[..self.count.get()].get(index as usize).map_or(null_mut(), |q| q.1.as_ptr())
    }
    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        let Some(i) = id.as_ref().and_then(|id| self.find(*id)) else { return null_mut() };
        if !index.is_null() {
            *index = i as i32;
        }
        self.queues[i].1.as_ptr()
    }
}

pub struct Vst3 {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    /// The controller is a separate object that has to be closed too.
    split: bool,
    links: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    handler: ComWrapper<Handler>,
    moves: Option<Consumer<(u32, f64)>>,
    /// Values the plugin shows, such as its meters.
    shown: Option<Consumer<(u32, f64)>>,
    view: Option<ComPtr<IPlugView>>,
    frame: Option<ComWrapper<FrameOf>>,
    running: bool,
    // Must outlive the plugin.
    _host: ComWrapper<Host>,
}

fn text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

unsafe fn make<I: Interface>(factory: &ComPtr<IPluginFactory>, cid: &TUID) -> Option<ComPtr<I>> {
    let mut obj = null_mut();
    let id = I::IID;
    let done = factory.createInstance(cid.as_ptr(), id.as_ptr() as FIDString, &mut obj);
    if done == kResultOk { ComPtr::from_raw(obj as *mut I) } else { None }
}

const SOUND: &str = "Audio Module Class";

unsafe fn start(path: &str) -> Result<ComPtr<IPluginFactory>, Failure> {
    let file = super::scan::binary(Path::new(path)).ok_or(Failure::Missing)?;
    // Stays loaded for good: plugins often leave threads behind.
    let dll = LoadLibraryExW(&HSTRING::from(file.as_path()), None, LOAD_WITH_ALTERED_SEARCH_PATH).map_err(|_| Failure::Missing)?;
    if let Some(init) = GetProcAddress(dll, s!("InitDll")) {
        let init: unsafe extern "system" fn() -> bool = std::mem::transmute(init);
        init();
    }
    let get = GetProcAddress(dll, s!("GetPluginFactory")).ok_or(Failure::Missing)?;
    let get: unsafe extern "system" fn() -> *mut IPluginFactory = std::mem::transmute(get);
    ComPtr::from_raw(get()).ok_or(Failure::Refused)
}

/// Reads the plugin's own description, without making one.
pub unsafe fn is_instrument(path: &str) -> Option<bool> {
    let factory = start(path).ok()?.cast::<IPluginFactory2>()?;
    let class = (0..factory.countClasses())
        .filter_map(|i| {
            let mut info: PClassInfo2 = std::mem::zeroed();
            (factory.getClassInfo2(i, &mut info) == kResultOk).then_some(info)
        })
        .find(|info| text(&info.category) == SOUND)?;
    let tags = text(&class.subCategories);
    let has = |tag: &str| tags.split('|').any(|t| t == tag);
    Some(has("Instrument") && !has("Fx"))
}

impl Vst3 {
    pub fn load(path: &str, state: Option<&[u8]>) -> Result<Self, Failure> {
        unsafe {
            let factory = start(path)?;

            let host = ComWrapper::new(Host);
            let context = host.to_com_ptr::<FUnknown>().ok_or(Failure::Refused)?;
            if let Some(f3) = factory.cast::<IPluginFactory3>() {
                f3.setHostContext(context.as_ptr());
            }
            let class = (0..factory.countClasses())
                .filter_map(|i| {
                    let mut info: PClassInfo = std::mem::zeroed();
                    (factory.getClassInfo(i, &mut info) == kResultOk).then_some(info)
                })
                .find(|info| text(&info.category) == SOUND)
                .ok_or(Failure::Refused)?;

            let component: ComPtr<IComponent> = make(&factory, &class.cid).ok_or(Failure::Refused)?;
            if component.initialize(context.as_ptr()) != kResultOk {
                return Err(Failure::Refused);
            }
            let processor = component.cast::<IAudioProcessor>().ok_or(Failure::Refused)?;

            let mut split = false;
            let controller = component.cast::<IEditController>().or_else(|| {
                let mut cid: TUID = [0; 16];
                if component.getControllerClassId(&mut cid) != kResultOk {
                    return None;
                }
                let c: ComPtr<IEditController> = make(&factory, &cid)?;
                split = c.initialize(context.as_ptr()) == kResultOk;
                split.then_some(c)
            });
            let (moves_tx, moves) = RingBuffer::new(1024);
            let handler = ComWrapper::new(Handler { moves: Mutex::new(moves_tx), dirty: AtomicBool::new(false) });
            // Closed again by `Drop` from here on.
            let mut me = Self {
                component,
                processor,
                controller,
                split,
                links: None,
                handler,
                moves: Some(moves),
                shown: None,
                view: None,
                frame: None,
                running: false,
                _host: host,
            };
            if let Some(c) = &me.controller {
                if let Some(h) = me.handler.as_com_ref::<IComponentHandler>() {
                    c.setComponentHandler(h.as_ptr());
                }
                if split {
                    if let (Some(a), Some(b)) = (me.component.cast::<IConnectionPoint>(), c.cast::<IConnectionPoint>()) {
                        a.connect(b.as_ptr());
                        b.connect(a.as_ptr());
                        me.links = Some((a, b));
                    }
                }
            }
            if me.component.getBusCount(kAudio, kInput) == 0 {
                return Err(Failure::Instrument);
            }
            if me.component.getBusCount(kAudio, kOutput) == 0 {
                return Err(Failure::Refused);
            }
            match state {
                Some(s) => me.restore(s),
                None => me.tell_controller(),
            }

            // Says no if it only does mono, and then keeps what it had.
            let (mut i, mut o) = (STEREO, STEREO);
            me.processor.setBusArrangements(&mut i, 1, &mut o, 1);
            let mut setup =
                ProcessSetup { processMode: 0, symbolicSampleSize: 0, maxSamplesPerBlock: BLOCK as i32, sampleRate: RATE as f64 };
            if me.processor.setupProcessing(&mut setup) != kResultOk {
                return Err(Failure::Refused);
            }
            me.component.activateBus(kAudio, kInput, 0, 1);
            me.component.activateBus(kAudio, kOutput, 0, 1);
            if me.component.setActive(1) != kResultOk {
                return Err(Failure::Refused);
            }
            // Plenty of plugins answer "not implemented" and work fine.
            me.processor.setProcessing(1);
            me.running = true;
            me.handler.dirty.store(false, Relaxed);
            Ok(me)
        }
    }

    unsafe fn tell_controller(&self) {
        let Some(c) = &self.controller else { return };
        let (_s, p) = stream(&[]);
        if self.component.getState(p.as_ptr()) == kResultOk {
            p.seek(0, 0, null_mut());
            c.setComponentState(p.as_ptr());
        }
    }

    unsafe fn restore(&self, state: &[u8]) {
        let Some((len, rest)) = state.split_at_checked(4) else { return };
        let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let Some((component, controller)) = rest.split_at_checked(len) else { return };
        let (_a, p) = stream(component);
        self.component.setState(p.as_ptr());
        if let Some(c) = &self.controller {
            p.seek(0, 0, null_mut());
            c.setComponentState(p.as_ptr());
            if !controller.is_empty() {
                let (_b, p) = stream(controller);
                c.setState(p.as_ptr());
            }
        }
    }

    /// Channels of every bus in one direction.
    unsafe fn buses(&self, dir: BusDirection) -> Vec<i32> {
        (0..self.component.getBusCount(kAudio, dir))
            .map(|i| {
                let mut info: BusInfo = std::mem::zeroed();
                self.component.getBusInfo(kAudio, dir, i, &mut info);
                info.channelCount.clamp(0, 64)
            })
            .collect()
    }
}

impl Instance for Vst3 {
    fn processor(&mut self) -> Option<Box<dyn Processor>> {
        let moves = self.moves.take()?;
        let (tx, rx) = RingBuffer::new(1024);
        self.shown = Some(rx);
        let (i, o) = unsafe { (self.buses(kInput), self.buses(kOutput)) };
        if i[0] == 0 || o[0] == 0 {
            return None;
        }
        let changes = || {
            let c = ComWrapper::new(Changes::new());
            let p = c.to_com_ptr().expect("is one");
            (c, p)
        };
        Some(Box::new(Sound {
            processor: self.processor.clone(),
            ins: Buses::new(&i),
            outs: Buses::new(&o),
            moves,
            shown: tx,
            to: changes(),
            from: changes(),
            context: ProcessContext {
                state: ProcessContext_::StatesAndFlags_::kTempoValid as u32,
                sampleRate: RATE as f64,
                tempo: 120.0,
                ..unsafe { std::mem::zeroed() }
            },
        }))
    }

    fn state(&self) -> Vec<u8> {
        unsafe {
            let (a, p) = stream(&[]);
            if self.component.getState(p.as_ptr()) != kResultOk {
                return Vec::new();
            }
            let component = a.data.take();
            let mut out = (component.len() as u32).to_le_bytes().to_vec();
            out.extend(component);
            if let Some(c) = &self.controller {
                let (b, p) = stream(&[]);
                if c.getState(p.as_ptr()) == kResultOk {
                    out.extend(b.data.take());
                }
            }
            out
        }
    }

    fn open(&mut self, parent: HWND) -> Option<(i32, i32)> {
        unsafe {
            let c = self.controller.as_ref()?;
            let view = ComPtr::from_raw(c.createView(c"editor".as_ptr()))?;
            if view.isPlatformTypeSupported(kPlatformTypeHWND) != kResultOk {
                return None;
            }
            let frame = ComWrapper::new(FrameOf(parent));
            view.setFrame(frame.as_com_ref::<IPlugFrame>()?.as_ptr());
            if let Some(s) = view.cast::<IPlugViewContentScaleSupport>() {
                s.setContentScaleFactor(GetDpiForWindow(parent) as f32 / 96.0);
            }
            let mut r = ViewRect { left: 0, top: 0, right: 0, bottom: 0 };
            view.getSize(&mut r);
            fit(parent, (r.right - r.left).max(100), (r.bottom - r.top).max(50));
            if view.attached(parent.0, kPlatformTypeHWND) != kResultOk {
                view.setFrame(null_mut());
                return None;
            }
            view.getSize(&mut r);
            self.view = Some(view);
            self.frame = Some(frame);
            Some(((r.right - r.left).max(100), (r.bottom - r.top).max(50)))
        }
    }

    fn close(&mut self) {
        if let Some(view) = self.view.take() {
            unsafe {
                view.setFrame(null_mut());
                view.removed();
            }
        }
        self.frame = None;
    }

    fn idle(&mut self) {
        let (Some(rx), Some(c)) = (&mut self.shown, &self.controller) else { return };
        while let Ok((id, v)) = rx.pop() {
            unsafe { c.setParamNormalized(id, v) };
        }
    }

    fn can_resize(&self) -> bool {
        self.view.as_ref().is_some_and(|v| unsafe { v.canResize() } == kResultTrue)
    }

    fn resize(&mut self, w: i32, h: i32) -> (i32, i32) {
        let Some(view) = &self.view else { return (w, h) };
        let mut r = ViewRect { left: 0, top: 0, right: w, bottom: h };
        unsafe {
            view.checkSizeConstraint(&mut r);
            let mut now = r;
            view.getSize(&mut now);
            if (now.right - now.left, now.bottom - now.top) != (r.right - r.left, r.bottom - r.top) {
                view.onSize(&mut r);
            }
        }
        (r.right - r.left, r.bottom - r.top)
    }

    fn take_dirty(&self) -> bool {
        self.handler.dirty.swap(false, Relaxed)
    }
}

impl Drop for Vst3 {
    fn drop(&mut self) {
        self.close();
        unsafe {
            if self.running {
                self.processor.setProcessing(0);
                self.component.setActive(0);
            }
            if let Some((a, b)) = self.links.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = self.controller.take() {
                c.setComponentHandler(null_mut());
                if self.split {
                    c.terminate();
                }
            }
            self.component.terminate();
        }
    }
}

/// Sound buffers for every bus, though only the first one carries anything.
struct Buses {
    data: Vec<Vec<f32>>,
    pointers: Vec<Vec<*mut f32>>,
    buses: Vec<AudioBusBuffers>,
    main: usize,
}

impl Buses {
    fn new(channels: &[i32]) -> Self {
        let total = channels.iter().sum::<i32>() as usize;
        let mut data = vec![vec![0.0; BLOCK]; total];
        let mut all = data.iter_mut().map(|d| d.as_mut_ptr());
        let mut pointers: Vec<Vec<*mut f32>> = channels.iter().map(|n| all.by_ref().take(*n as usize).collect()).collect();
        let buses = pointers
            .iter_mut()
            .map(|p| AudioBusBuffers {
                numChannels: p.len() as i32,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 { channelBuffers32: if p.is_empty() { null_mut() } else { p.as_mut_ptr() } },
            })
            .collect();
        Self { data, main: pointers[0].len(), pointers, buses }
    }
}

struct Sound {
    processor: ComPtr<IAudioProcessor>,
    ins: Buses,
    outs: Buses,
    moves: Consumer<(u32, f64)>,
    shown: Producer<(u32, f64)>,
    to: (ComWrapper<Changes>, ComPtr<IParameterChanges>),
    from: (ComWrapper<Changes>, ComPtr<IParameterChanges>),
    context: ProcessContext,
}
unsafe impl Send for Sound {}

impl Processor for Sound {
    fn process(&mut self, block: &mut [Frame]) {
        let n = block.len();
        for (i, f) in block.iter().enumerate() {
            if self.ins.main == 1 {
                self.ins.data[0][i] = (f[0] + f[1]) / 2.0;
            } else {
                self.ins.data[0][i] = f[0];
                self.ins.data[1][i] = f[1];
            }
        }
        let to = &self.to.0;
        to.count.set(0);
        self.from.0.count.set(0);
        while let Ok(&(id, v)) = self.moves.peek() {
            let Some(at) = to.find(id) else { break };
            to.queues[at].0.value.set(v);
            let _ = self.moves.pop();
        }
        for b in self.ins.buses.iter_mut().chain(&mut self.outs.buses) {
            b.silenceFlags = 0;
        }
        debug_assert_eq!(self.ins.pointers.len(), self.ins.buses.len());
        let mut data = ProcessData {
            processMode: 0,
            symbolicSampleSize: 0,
            numSamples: n as i32,
            numInputs: self.ins.buses.len() as i32,
            numOutputs: self.outs.buses.len() as i32,
            inputs: self.ins.buses.as_mut_ptr(),
            outputs: self.outs.buses.as_mut_ptr(),
            inputParameterChanges: self.to.1.as_ptr(),
            outputParameterChanges: self.from.1.as_ptr(),
            inputEvents: null::<c_void>() as *mut _,
            outputEvents: null::<c_void>() as *mut _,
            processContext: &mut self.context,
        };
        if unsafe { self.processor.process(&mut data) } != kResultOk {
            return;
        }
        self.context.projectTimeSamples += n as i64;
        let from = &self.from.0;
        for (q, _) in &from.queues[..from.count.get()] {
            let _ = self.shown.push((q.id.get(), q.value.get()));
        }
        let right = 1.min(self.outs.main - 1);
        for (i, f) in block.iter_mut().enumerate() {
            *f = [self.outs.data[0][i], self.outs.data[right][i]];
        }
    }
}

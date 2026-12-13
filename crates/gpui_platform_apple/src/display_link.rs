use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes};
pub use objc2_quartz_core::CADisplayLink;
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

/// Two frames closer than this belong together (typing, a scroll, an animation) and run the
/// link; a frame further from the one before it is a lone one (a caret's blink, a clock's
/// second), drawn by one request with the link left paused. A paused link that resumes for a
/// single frame keeps waking the process for about ten refreshes after it pauses again.
const TOGETHER: Duration = Duration::from_millis(200);

struct DisplayLinkTargetIvars {
    callback: Box<dyn Fn()>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DisplayLinkTargetIvars]
    struct DisplayLinkTarget;

    unsafe impl NSObjectProtocol for DisplayLinkTarget {}

    impl DisplayLinkTarget {
        #[unsafe(method(displayLinkFired:))]
        fn display_link_fired(&self, _link: &CADisplayLink) {
            // The callback may drop its `DisplayLink`, which calls `invalidate`
            // and releases the link's strong reference to `self`.
            let target = self.retain();
            (target.ivars().callback)();
        }
    }
);

impl DisplayLinkTarget {
    fn new(main_thread: MainThreadMarker, callback: impl Fn() + 'static) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(DisplayLinkTargetIvars {
            callback: Box::new(callback),
        });
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// A main-run-loop `CADisplayLink` shared across Apple platforms (macOS 14+ and
/// iOS/iPadOS).
///
/// Unlike `CAMetalDisplayLink`, `CADisplayLink` only paces frames: the renderer
/// acquires drawables from `CAMetalLayer` and presents them immediately instead
/// of queuing them for a `targetPresentationTimestamp` several refreshes ahead.
pub struct DisplayLink {
    link: Retained<CADisplayLink>,
    target: Retained<DisplayLinkTarget>,
    invalidated: Cell<bool>,
    _main_thread: MainThreadMarker,
}

impl DisplayLink {
    /// Starts delivering vsync ticks on the main run loop in common modes using
    /// the `CADisplayLink` returned by `create(target, selector)`.
    pub fn new(
        main_thread: MainThreadMarker,
        create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>,
        callback: impl Fn() + 'static,
    ) -> Self {
        Self::build(main_thread, false, create, callback)
    }

    /// Creates a `CADisplayLink` registered on the main run loop in common
    /// modes, initially paused until [`Self::set_paused`] resumes it.
    pub fn new_paused(
        main_thread: MainThreadMarker,
        create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>,
        callback: impl Fn() + 'static,
    ) -> Self {
        Self::build(main_thread, true, create, callback)
    }

    fn build(
        main_thread: MainThreadMarker,
        paused: bool,
        create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>,
        callback: impl Fn() + 'static,
    ) -> Self {
        let target = DisplayLinkTarget::new(main_thread, callback);
        let link = Self::attach(&target, paused, create);
        Self {
            link,
            target,
            invalidated: Cell::new(false),
            _main_thread: main_thread,
        }
    }

    fn attach(
        target: &DisplayLinkTarget,
        paused: bool,
        create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>,
    ) -> Retained<CADisplayLink> {
        let link = create(target, sel!(displayLinkFired:));
        link.setPaused(paused);
        // SAFETY: `DisplayLinkTarget` is main-thread-only, so this runs on the
        // main thread, and the main run loop outlives the link.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        link
    }

    /// Replaces the `CADisplayLink` with a new one from `create`, keeping the
    /// callback and paused state. Does nothing once invalidated.
    pub fn recreate(&mut self, create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>) {
        if self.is_invalidated() {
            return;
        }
        let paused = self.is_paused();
        self.link.invalidate();
        self.link = Self::attach(&self.target, paused, create);
    }

    /// Starts delivering vsync ticks for the main display on iOS/iPadOS.
    #[cfg(target_os = "ios")]
    pub fn for_main_display(main_thread: MainThreadMarker, callback: impl Fn() + 'static) -> Self {
        Self::new(
            main_thread,
            |target, selector| {
                // SAFETY: `DisplayLink::new` supplies a target implementing `selector`.
                unsafe { CADisplayLink::displayLinkWithTarget_selector(target, selector) }
            },
            callback,
        )
    }

    pub fn set_paused(&self, paused: bool) {
        self.link.setPaused(paused);
    }

    pub fn is_paused(&self) -> bool {
        self.link.isPaused()
    }

    pub fn invalidate(&self) {
        if !self.invalidated.replace(true) {
            self.link.invalidate();
        }
    }

    pub fn is_invalidated(&self) -> bool {
        self.invalidated.get()
    }
}

impl Drop for DisplayLink {
    fn drop(&mut self) {
        self.invalidate();
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DisplayLinkDebugState {
    pub attached: bool,
    pub active: bool,
    pub paused: bool,
    pub woken: bool,
}

#[derive(Default)]
struct FrameDemand {
    /// Whether the owner currently permits display-link ticks (e.g. visible and
    /// not inside a synchronous transaction draw).
    active: Cell<bool>,
    /// Whether GPUI asked for a frame since the current tick began.
    woken: Cell<bool>,
    /// Whether GPUI has presented since the previous tick began.
    presented: Cell<bool>,
    /// When the last frame began, a tick's or a lone one's.
    last_frame: Cell<Option<Instant>>,
    /// A lone frame was asked for and has not begun.
    lone: Cell<bool>,
    /// A frame (a tick's or a lone one's) is being made.
    in_frame: Cell<bool>,
}

/// What a wake does to a paused link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// Nothing more: the link runs, the window is not shown, or a lone frame is on its way.
    Nothing,
    /// Resume the link: this frame comes close after the last one.
    Resume,
    /// Draw one frame and leave the link paused.
    Lone,
}

impl FrameDemand {
    fn stop(&self) {
        self.active.set(false);
        self.presented.set(false);
    }

    fn wake(&self) -> bool {
        self.woken.set(true);
        self.active.get()
    }

    fn can_draw_early(&self) -> bool {
        self.active.get() && !self.presented.get()
    }

    fn begin_frame(&self, now: Instant) {
        self.woken.set(false);
        self.presented.set(false);
        self.lone.set(false);
        self.in_frame.set(true);
        self.last_frame.set(Some(now));
    }

    /// A wake of an active window whose link is paused: a lone frame, unless one is on its way,
    /// or the frame being made has not presented yet (it serves the wake: GPUI asks for a frame
    /// for every window still invalidated as it settles its effects, also inside the frame that
    /// draws it), or the last frame began less than [`TOGETHER`] ago (the link resumes).
    fn wake_paused(&self, now: Instant) -> Wake {
        if self.lone.get() || (self.in_frame.get() && !self.presented.get()) {
            Wake::Nothing
        } else if self
            .last_frame
            .get()
            .is_some_and(|last| now.saturating_duration_since(last) < TOGETHER)
        {
            Wake::Resume
        } else {
            self.lone.set(true);
            Wake::Lone
        }
    }

    /// A frame ended: whether the link pauses. A frame that leaves the link paused (a lone one, or
    /// the tick that pauses it) lets the next input draw at once: no tick will begin to allow it.
    fn end_frame(&self, paused: bool) -> bool {
        self.in_frame.set(false);
        let pause = paused || self.should_pause_after_frame();
        if pause {
            self.presented.set(false);
        }
        pause
    }

    fn should_pause_after_frame(&self) -> bool {
        !self.presented.get() && !self.woken.get()
    }
}

/// Demand-driven `CADisplayLink` frame state shared with GPUI's frame waker so
/// that waking a paused link does not need to acquire a platform window lock.
///
/// The link pauses after any tick in which GPUI neither presented nor asked for
/// another frame, so an idle window receives no callbacks; a frame asked for long
/// after the last one is drawn alone without resuming it ([`Wake::Lone`]).
pub struct DisplayLinkFrames {
    link: RefCell<DisplayLink>,
    demand: FrameDemand,
}

impl DisplayLinkFrames {
    pub fn new(
        main_thread: MainThreadMarker,
        create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>,
        callback: impl Fn() + 'static,
    ) -> Self {
        Self {
            link: RefCell::new(DisplayLink::new_paused(main_thread, create, callback)),
            demand: FrameDemand::default(),
        }
    }

    pub fn resume(&self) {
        self.demand.active.set(true);
        self.demand.lone.set(false);
        self.link.borrow().set_paused(false);
    }

    pub fn stop(&self) {
        self.demand.stop();
        self.link.borrow().set_paused(true);
    }

    pub fn invalidate(&self) {
        self.demand.stop();
        self.link.borrow().invalidate();
    }

    /// Replaces the `CADisplayLink` with a new one from `create`, keeping the
    /// frame demand and paused state.
    pub fn rebuild(&self, create: impl FnOnce(&AnyObject, Sel) -> Retained<CADisplayLink>) {
        self.link.borrow_mut().recreate(create);
    }

    /// GPUI has work for a frame. [`Wake::Lone`]: the caller draws one frame soon (on a later
    /// turn of the main run loop, through [`Self::begin_frame`]); the link stays paused.
    pub fn wake(&self) -> Wake {
        let wake = if !self.demand.wake() || !self.link.borrow().is_paused() {
            Wake::Nothing
        } else {
            self.demand.wake_paused(Instant::now())
        };
        if wake == Wake::Resume {
            self.link.borrow().set_paused(false);
        }
        wake
    }

    /// Whether the lone frame a wake asked for is still owed: no tick began since, and the
    /// window is still shown.
    pub fn lone_frame_owed(&self) -> bool {
        self.demand.lone.get() && self.demand.active.get()
    }

    /// Whether the window is shown as far as this link knows ([`Self::resume`] since the last [`Self::stop`]).
    pub fn is_active(&self) -> bool {
        self.demand.active.get()
    }

    pub fn has_pending_wake(&self) -> bool {
        self.demand.woken.get()
    }

    pub fn clear_pending_wake(&self) {
        self.demand.woken.set(false);
    }

    pub fn did_present(&self) {
        self.demand.presented.set(true);
    }

    /// Whether an input-triggered draw can present immediately without
    /// presenting more than once in the current refresh interval.
    pub fn can_draw_early(&self) -> bool {
        self.demand.can_draw_early()
    }

    pub fn begin_frame(&self) {
        self.demand.begin_frame(Instant::now());
    }

    /// Ends a frame (a tick's or a lone one's), pausing the link if GPUI neither
    /// presented nor asked for another frame while it ran. Returns whether it paused.
    pub fn end_frame(&self) -> bool {
        let pause = self.demand.end_frame(self.link.borrow().is_paused());
        if pause {
            self.link.borrow().set_paused(true);
        }
        pause
    }

    pub fn debug_state(&self) -> DisplayLinkDebugState {
        DisplayLinkDebugState {
            attached: !self.link.borrow().is_invalidated(),
            active: self.demand.active.get(),
            paused: self.link.borrow().is_paused(),
            woken: self.demand.woken.get(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_pause_only_when_gpui_neither_presents_nor_asks_again() {
        let demand = FrameDemand::default();

        demand.begin_frame(Instant::now());
        demand.presented.set(true);
        assert!(
            !demand.should_pause_after_frame(),
            "a frame that presented keeps the link running"
        );

        demand.begin_frame(Instant::now());
        demand.wake();
        assert!(
            !demand.should_pause_after_frame(),
            "a wake during the tick, like a throttled frame's retry, keeps it running"
        );

        demand.wake();
        demand.begin_frame(Instant::now());
        assert!(
            demand.should_pause_after_frame(),
            "a wake before the tick was served by it"
        );

        demand.presented.set(true);
        demand.begin_frame(Instant::now());
        assert!(
            demand.should_pause_after_frame(),
            "a present before the tick, like an input-driven frame, was not this tick's"
        );

        demand.begin_frame(Instant::now());
        assert!(
            demand.should_pause_after_frame(),
            "an idle tick pauses the link"
        );
    }

    #[test]
    fn early_draws_cap_at_one_present_until_next_tick() {
        let demand = FrameDemand::default();
        assert!(
            !demand.can_draw_early(),
            "an inactive link does not draw early"
        );

        demand.active.set(true);
        assert!(
            demand.can_draw_early(),
            "idle active window draws the first keypress immediately"
        );

        demand.presented.set(true);
        assert!(
            !demand.can_draw_early(),
            "a second keypress before vsync waits for the display-link tick"
        );

        demand.begin_frame(Instant::now());
        assert!(
            demand.can_draw_early(),
            "the next vsync tick re-allows an early draw once idle"
        );

        demand.presented.set(true);
        demand.stop();
        assert!(!demand.can_draw_early());
        demand.active.set(true);
        assert!(
            demand.can_draw_early(),
            "stopping resets the presented flag"
        );
    }

    #[test]
    fn a_lone_frame_leaves_the_link_paused_and_close_frames_resume_it() {
        let demand = FrameDemand::default();
        let t0 = Instant::now();
        assert_eq!(
            demand.wake_paused(t0),
            Wake::Lone,
            "a window's first frame is a lone one"
        );
        assert_eq!(
            demand.wake_paused(t0),
            Wake::Nothing,
            "a lone frame on its way serves a second wake"
        );

        demand.begin_frame(t0);
        assert_eq!(
            demand.wake_paused(t0 + Duration::from_millis(1)),
            Wake::Nothing,
            "a wake inside a frame before its present is served by that frame"
        );
        demand.presented.set(true);
        assert_eq!(
            demand.wake_paused(t0 + Duration::from_millis(5)),
            Wake::Resume,
            "work asked for after a frame's present (an animation's next frame) runs the link"
        );
        assert!(!demand.end_frame(false), "the frame presented");

        demand.begin_frame(t0 + Duration::from_millis(16));
        assert!(demand.end_frame(false), "an idle tick pauses the link");
        assert_eq!(
            demand.wake_paused(t0 + TOGETHER + Duration::from_millis(16)),
            Wake::Lone,
            "a blink after the last frame's start by TOGETHER or more is a lone frame"
        );
        assert!(demand.lone.get());
        demand.active.set(true);
        demand.begin_frame(t0 + Duration::from_millis(400));
        assert!(!demand.lone.get(), "the lone frame began");
        demand.presented.set(true);
        assert!(demand.end_frame(true), "the link stays paused");
        assert!(
            demand.can_draw_early(),
            "a key after a lone frame draws at once: no tick will begin to allow it"
        );
    }
}

//! Scrolling as a Mac scrolls, through real elements: the latch over nested areas, the glide of
//! a wheel's notch, the stretch past an edge kept out of the offset, a bottom-aligned list under
//! the glide, touch pans without phases.

use crate::{
    self as gpui, AppContext as _, Context, InteractiveElement as _, IntoElement, ListAlignment,
    ListState, ParentElement as _, Render, ScrollDelta, ScrollEvent, ScrollHandle, ScrollPhase,
    ScrollSource, StatefulInteractiveElement as _, Styled as _, TestAppContext,
    UniformListScrollHandle, VisualTestContext, Window, div, list, point, px, size, uniform_list,
};
use std::time::Duration;

struct Nested {
    page: ScrollHandle,
    list: ScrollHandle,
}

impl Render for Nested {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // A page 200 tall over 1,000 of content; inside it at the top, a list 100 tall over 500.
        div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.page)
            .child(
                div()
                    .id("list")
                    .h(px(100.))
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.list)
                    .child(div().h(px(500.)).w_full()),
            )
            .child(div().h(px(900.)).w_full())
    }
}

fn gesture(phase: ScrollPhase, dy: f32, at: f32) -> ScrollEvent {
    ScrollEvent {
        position: point(px(50.), px(at)),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        scroll_phase: phase,
        ..Default::default()
    }
}

fn notch(lines: f32, at: f32) -> ScrollEvent {
    ScrollEvent {
        position: point(px(50.), px(at)),
        delta: ScrollDelta::Lines(point(0., lines)),
        ..Default::default()
    }
}

fn nested(
    cx: &mut TestAppContext,
) -> (
    &mut VisualTestContext,
    ScrollHandle,
    ScrollHandle,
    impl Fn(&mut VisualTestContext),
) {
    let cx = cx.add_empty_window();
    let (page, list) = (ScrollHandle::new(), ScrollHandle::new());
    let view = cx.update(|_, cx| {
        cx.new(|_| Nested {
            page: page.clone(),
            list: list.clone(),
        })
    });
    let draw = move |cx: &mut VisualTestContext| {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
    };
    draw(cx);
    (cx, page, list, draw)
}

#[gpui::test]
fn a_gesture_begun_on_the_list_never_moves_the_page(cx: &mut TestAppContext) {
    let (cx, page, list, draw) = nested(cx);
    cx.simulate_event(gesture(ScrollPhase::Began, 0., 50.));
    for _ in 0..3 {
        cx.simulate_event(gesture(ScrollPhase::Changed, -10., 50.));
        draw(cx);
    }
    assert_eq!(list.offset().y, px(-30.));
    assert_eq!(page.offset().y, px(0.));
    // The pointer leaves the list for the page: the gesture and its momentum stay with the list.
    cx.simulate_event(gesture(ScrollPhase::Changed, -10., 150.));
    cx.simulate_event(gesture(ScrollPhase::Ended, 0., 150.));
    cx.simulate_event(gesture(ScrollPhase::MomentumBegan, -10., 150.));
    cx.simulate_event(gesture(ScrollPhase::Momentum, -10., 150.));
    cx.simulate_event(gesture(ScrollPhase::MomentumEnded, 0., 150.));
    draw(cx);
    assert_eq!(list.offset().y, px(-60.));
    assert_eq!(page.offset().y, px(0.));

    // The list at its end: a gesture pulling further stretches the list, the page stays.
    list.set_offset(point(px(0.), px(-400.)));
    draw(cx);
    cx.simulate_event(gesture(ScrollPhase::Began, 0., 50.));
    for _ in 0..10 {
        cx.simulate_event(gesture(ScrollPhase::Changed, -10., 50.));
        draw(cx);
    }
    assert_eq!(page.offset().y, px(0.));
    assert_eq!(
        list.offset().y,
        px(-400.),
        "the offset stays inside the content"
    );
    assert!(
        list.overscroll().y < px(-10.),
        "stretched: {:?}",
        list.overscroll()
    );
    // The fingers lift: the list springs back and rests within 600 ms.
    cx.simulate_event(gesture(ScrollPhase::Ended, 0., 50.));
    cx.background_executor
        .advance_clock(Duration::from_millis(600));
    draw(cx);
    assert_eq!(list.overscroll().y, px(0.));

    // A wheel's notch on the list at its end moves the page (one area an event), and glides
    // there.
    cx.simulate_event(notch(-3., 50.));
    draw(cx);
    assert_eq!(list.offset().y, px(-400.));
    let start = page.offset().y;
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(cx);
    let mid = page.offset().y;
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    draw(cx);
    let end = page.offset().y;
    assert!(
        start > mid && mid > end && end < px(0.),
        "glided from {start:?} through {mid:?} to {end:?}"
    );
}

#[gpui::test]
fn a_stretched_uniform_list_lays_out_from_the_clamped_offset(cx: &mut TestAppContext) {
    struct Rows(UniformListScrollHandle);
    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            uniform_list("rows", 2000, |range, _, _| {
                range
                    .map(|_| div().h(px(20.)).w_full().into_any_element())
                    .collect()
            })
            .track_scroll(&self.0)
            .size_full()
        }
    }
    let cx = cx.add_empty_window();
    let handle = UniformListScrollHandle::new();
    let view = cx.update(|_, cx| cx.new(|_| Rows(handle.clone())));
    let draw = |cx: &mut VisualTestContext| {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(200.)), |_, _| {
            view.clone().into_any_element()
        });
    };
    draw(cx);
    cx.simulate_event(gesture(ScrollPhase::Began, 0., 50.));
    for _ in 0..20 {
        cx.simulate_event(gesture(ScrollPhase::Changed, 12., 50.));
        draw(cx);
    }
    let base = handle.0.borrow().base_handle.clone();
    assert_eq!(base.offset().y, px(0.));
    assert!(base.overscroll().y > px(20.), "{:?}", base.overscroll());
}

#[gpui::test]
fn a_page_key_glides_by_the_handle(cx: &mut TestAppContext) {
    let (cx, page, _list, draw) = nested(cx);
    cx.update(|window, _| page.glide_by(point(px(0.), px(-160.)), window));
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(cx);
    assert!(page.offset().y > px(-160.) && page.offset().y < px(0.));
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    draw(cx);
    assert_eq!(page.offset().y, px(-160.));
    // A glide past the end rests at the end.
    cx.update(|window, _| page.glide_by(point(px(0.), px(-5000.)), window));
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    draw(cx);
    assert_eq!(page.offset().y, px(-800.));
}

#[gpui::test]
fn a_touch_pan_moves_one_area_at_once_and_never_stretches(cx: &mut TestAppContext) {
    let (cx, page, list, draw) = nested(cx);
    let pan = |dy: f32| ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        source: ScrollSource::Touch,
        ..Default::default()
    };
    cx.simulate_event(pan(-30.));
    draw(cx);
    assert_eq!((list.offset().y, page.offset().y), (px(-30.), px(0.)));
    // Past the list's end the pan moves the page, and nothing is drawn past an edge.
    list.set_offset(point(px(0.), px(-400.)));
    draw(cx);
    cx.simulate_event(pan(-30.));
    draw(cx);
    assert_eq!((list.offset().y, page.offset().y), (px(-400.), px(-30.)));
    assert_eq!(list.overscroll(), Default::default());
    assert_eq!(page.overscroll(), Default::default());
}

/// A chat: a bottom-aligned list resting at its end. A notch up glides away from the end and
/// anchors the list there; a notch back down glides to the end, where it follows new items.
#[gpui::test]
fn a_bottom_aligned_list_glides_off_its_end_and_back(cx: &mut TestAppContext) {
    struct Chat(ListState);
    impl Render for Chat {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.0.clone(), |_, _, _| {
                div().h(px(20.)).w_full().into_any_element()
            })
            .w_full()
            .h_full()
        }
    }
    let cx = cx.add_empty_window();
    let state = ListState::new(50, ListAlignment::Bottom, px(10.)).measure_all();
    let view = cx.update(|_, cx| cx.new(|_| Chat(state.clone())));
    let draw = |cx: &mut VisualTestContext| {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, _| {
            view.clone().into_any_element()
        });
    };
    draw(cx);
    assert_eq!(state.logical_scroll_top().item_ix, 50, "at the end");

    // Three lines up, 20 px each: from 900 toward 840.
    cx.simulate_event(notch(3., 50.));
    draw(cx);
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(cx);
    let mid = state.logical_scroll_top();
    assert!(
        (42..45).contains(&mid.item_ix),
        "mid-glide: {} + {:?}",
        mid.item_ix,
        mid.offset_in_item
    );
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    draw(cx);
    let rest = state.logical_scroll_top();
    assert_eq!((rest.item_ix, rest.offset_in_item), (42, px(0.)));

    // Back down to the end: the anchor is let go, so new items keep the end in view.
    cx.simulate_event(notch(-3., 50.));
    draw(cx);
    cx.background_executor
        .advance_clock(Duration::from_millis(250));
    draw(cx);
    assert_eq!(state.logical_scroll_top().item_ix, 50, "back at the end");
    state.splice(50..50, 5);
    draw(cx);
    assert_eq!(
        state.logical_scroll_top().item_ix,
        55,
        "follows the new items"
    );
}

/// A chat whose items above the end are not measured yet: a notch glides up without a jump
/// (measuring items under the glide moves the motion with them), resting no further than the
/// measured items reach, as a scroll does; the next notch goes on from there.
#[gpui::test]
fn an_unmeasured_chat_glides_up_without_a_jump(cx: &mut TestAppContext) {
    struct Chat(ListState);
    impl Render for Chat {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.0.clone(), |_, _, _| {
                div().h(px(20.)).w_full().into_any_element()
            })
            .w_full()
            .h_full()
        }
    }
    let cx = cx.add_empty_window();
    let state = ListState::new(50, ListAlignment::Bottom, px(10.));
    let view = cx.update(|_, cx| cx.new(|_| Chat(state.clone())));
    let draw = |cx: &mut VisualTestContext| {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, _| {
            view.clone().into_any_element()
        });
    };
    let top = |state: &ListState| {
        let top = state.logical_scroll_top();
        top.item_ix as f32 * 20. + f32::from(top.offset_in_item)
    };
    draw(cx);
    let mut last = 50. * 20.;
    for notch_ix in 0..2 {
        cx.simulate_event(notch(3., 50.));
        for _ in 0..10 {
            draw(cx);
            let now = top(&state);
            assert!(now <= last, "notch {notch_ix}: {now} after {last}");
            last = now;
            cx.background_executor
                .advance_clock(Duration::from_millis(25));
        }
    }
    assert!(last < 44. * 20., "the second notch went on: {last}");
}

/// An item above the top grows under a glide (an image loaded in a chat): the list keeps its
/// anchor, so the top's pixels move, and the glide moves with them to the notch's target instead
/// of stopping as if a programme had moved the list.
#[gpui::test]
fn an_item_growing_above_moves_the_glide_with_it(cx: &mut TestAppContext) {
    use crate::ListOffset;
    use std::{cell::Cell, rc::Rc};
    struct Feed(ListState, Rc<Cell<f32>>);
    impl Render for Feed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let grown = self.1.clone();
            list(self.0.clone(), move |ix, _, _| {
                let height = if ix == 2 { grown.get() } else { 20. };
                div().h(px(height)).w_full().into_any_element()
            })
            .w_full()
            .h_full()
        }
    }
    let cx = cx.add_empty_window();
    let state = ListState::new(50, ListAlignment::Top, px(10.)).measure_all();
    let grown = Rc::new(Cell::new(20.));
    let view = cx.update(|_, cx| cx.new(|_| Feed(state.clone(), grown.clone())));
    let draw = |cx: &mut VisualTestContext| {
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, _| {
            view.clone().into_any_element()
        });
    };
    draw(cx);
    state.scroll_to(ListOffset {
        item_ix: 10,
        offset_in_item: px(0.),
    });
    draw(cx);
    cx.simulate_event(notch(-3., 50.));
    draw(cx);
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(cx);
    grown.set(120.);
    state.remeasure_items(2..3);
    for _ in 0..10 {
        cx.background_executor
            .advance_clock(Duration::from_millis(25));
        draw(cx);
    }
    let rest = state.logical_scroll_top();
    assert_eq!((rest.item_ix, rest.offset_in_item), (13, px(0.)));
}

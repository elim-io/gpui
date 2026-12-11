//! Elements in a window with an AccessKit client attached: what the tree
//! holds and what a client's action does.

use crate::{
    self as gpui, AnyView, AppContext as _, Bounds, ClickEvent, Context, Entity,
    InteractiveElement, IntoElement, KeyboardButton, ParentElement, Render,
    StatefulInteractiveElement, StyleRefinement, Styled, TestAppContext, VisualTestContext, Window,
    div, point, px, size,
};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use std::{cell::RefCell, rc::Rc};

/// The node labelled `label` in the last frame's tree.
pub(super) fn node(window: &Window, label: &str) -> Option<(NodeId, Node)> {
    window
        .a11y
        .last_tree()?
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .map(|(id, node)| (*id, node.clone()))
}

/// A client's `action` on the node labelled `label`; the frame it causes is drawn.
pub(super) fn act(cx: &mut VisualTestContext, label: &str, action: Action) {
    cx.update(|window, cx| {
        let (target_node, _) = node(window, label).expect("the node is in the tree");
        window.handle_a11y_action(
            ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            },
            cx,
        );
    });
    cx.run_until_parked();
}

/// A view in a window with a client attached, its first tree drawn.
pub(super) fn open<V: Render + 'static>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(build);
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (view, cx)
}

#[derive(Default)]
struct Pressed {
    save: Vec<ClickEvent>,
    delete: usize,
    under: usize,
    cover: usize,
    own: usize,
    own_click: usize,
}

struct Controls {
    pressed: Rc<RefCell<Pressed>>,
}

impl Render for Controls {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pressed = &self.pressed;
        let on = |f: fn(&mut Pressed)| {
            let pressed = pressed.clone();
            move |_: &ClickEvent, _: &mut Window, _: &mut gpui::App| f(&mut pressed.borrow_mut())
        };
        let save = pressed.clone();
        div()
            .id("controls")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("save")
                    .role(Role::Button)
                    .aria_label("Save")
                    .aria_class_name("Button")
                    .w(px(100.))
                    .h(px(20.))
                    .on_click(move |event, _, _| save.borrow_mut().save.push(event.clone())),
            )
            .child(
                div()
                    .id("delete")
                    .role(Role::Button)
                    .aria_label("Delete")
                    .aria_disabled(true)
                    .h(px(20.))
                    .on_click(on(|p| p.delete += 1)),
            )
            .child(
                div()
                    .id("confirm")
                    .role(Role::AlertDialog)
                    .aria_label("Discard changes")
                    .aria_modal(true)
                    .h(px(20.)),
            )
            // A row covered by a part drawn over it (a toast, a drag preview):
            // the cover takes the pointer, the row takes the client's press.
            .child(
                div()
                    .relative()
                    .h(px(20.))
                    .child(
                        div()
                            .id("under")
                            .role(Role::Button)
                            .aria_label("Under")
                            .size_full()
                            .on_click(on(|p| p.under += 1)),
                    )
                    .child(
                        div()
                            .id("cover")
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .on_click(on(|p| p.cover += 1)),
                    ),
            )
            .child({
                let own = pressed.clone();
                div()
                    .id("own")
                    .role(Role::Button)
                    .aria_label("Own")
                    .h(px(20.))
                    .on_click(on(|p| p.own_click += 1))
                    .on_a11y_action(Action::Click, move |_, _, _| own.borrow_mut().own += 1)
            })
    }
}

fn controls(cx: &mut TestAppContext) -> (Rc<RefCell<Pressed>>, &mut VisualTestContext) {
    let pressed = Rc::new(RefCell::new(Pressed::default()));
    let (_, cx) = open(cx, {
        let pressed = pressed.clone();
        |_, _| Controls { pressed }
    });
    (pressed, cx)
}

#[gpui::test]
fn the_tree_holds_the_disabled_modal_and_class_states(cx: &mut TestAppContext) {
    let (_, cx) = controls(cx);
    cx.update(|window, _| {
        let (_, save) = node(window, "Save").expect("save");
        assert_eq!(save.class_name(), Some("Button"));
        assert!(save.supports_action(Action::Click));
        assert!(!save.is_disabled());
        assert!(!save.is_modal());

        let (_, delete) = node(window, "Delete").expect("delete");
        assert!(delete.is_disabled());
        assert!(
            !delete.supports_action(Action::Click),
            "a disabled element lists no press"
        );
        assert_eq!(delete.class_name(), None);

        let (_, confirm) = node(window, "Discard changes").expect("confirm");
        assert!(confirm.is_modal());
    });
}

#[gpui::test]
fn a_press_is_a_keyboard_click_on_the_element(cx: &mut TestAppContext) {
    let (pressed, cx) = controls(cx);
    act(cx, "Save", Action::Click);
    let pressed = pressed.borrow();
    assert_eq!(pressed.save.len(), 1);
    let ClickEvent::Keyboard(event) = &pressed.save[0] else {
        panic!("the press is a keyboard click, not a synthesized mouse click");
    };
    assert_eq!(event.button, KeyboardButton::Enter);
    assert_eq!(
        event.bounds,
        Bounds::new(point(px(0.), px(0.)), size(px(100.), px(20.)))
    );
}

#[gpui::test]
fn a_press_reaches_a_covered_element(cx: &mut TestAppContext) {
    let (pressed, cx) = controls(cx);
    act(cx, "Under", Action::Click);
    let pressed = pressed.borrow();
    assert_eq!(
        pressed.under, 1,
        "the pressed node's element takes the press"
    );
    assert_eq!(pressed.cover, 0, "the element over it takes none");
}

#[gpui::test]
fn a_disabled_element_takes_no_press(cx: &mut TestAppContext) {
    let (pressed, cx) = controls(cx);
    act(cx, "Delete", Action::Click);
    assert_eq!(pressed.borrow().delete, 0);
}

#[gpui::test]
fn an_own_click_action_wins_over_the_click_listeners(cx: &mut TestAppContext) {
    let (pressed, cx) = controls(cx);
    act(cx, "Own", Action::Click);
    let pressed = pressed.borrow();
    assert_eq!(pressed.own, 1);
    assert_eq!(pressed.own_click, 0);
}

struct Cached {
    renders: usize,
    child: Entity<CachedChild>,
}

struct CachedChild;

impl Render for CachedChild {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("cached-label")
            .role(Role::Label)
            .aria_label("Cached")
            .size_full()
    }
}

impl Render for Cached {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        div()
            .id("outer")
            .size_full()
            .child(
                div()
                    .id("renders")
                    .role(Role::Label)
                    .aria_label(format!("renders {}", self.renders))
                    .h(px(20.)),
            )
            .child(AnyView::from(self.child.clone()).cached(StyleRefinement::default().size_full()))
    }
}

#[gpui::test]
fn a_cached_view_keeps_its_nodes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, |_, cx| Cached {
        renders: 0,
        child: cx.new(|_| CachedChild),
    });
    let renders = view.read_with(cx, |view, _| view.renders);
    cx.update(|window, _| assert!(node(window, "Cached").is_some()));

    // The outer view redraws, the cached child is clean: a frame that would
    // reuse the child's prepaint, and with it lose the child's nodes.
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| view.renders) > renders,
        "a second frame was drawn"
    );
    cx.update(|window, _| {
        assert!(
            node(window, "Cached").is_some(),
            "the cached child's node is in the second frame's tree"
        );
    });
}

#[gpui::test]
fn the_test_hooks_read_and_drive_the_tree(cx: &mut TestAppContext) {
    let pressed = Rc::new(RefCell::new(Pressed::default()));
    let (_, cx) = cx.add_window_view({
        let pressed = pressed.clone();
        |_, _| Controls { pressed }
    });
    cx.update(|window, _| assert!(window.a11y_tree().is_none(), "no client, no tree"));

    cx.update(|window, _| window.a11y_force_active());
    cx.run_until_parked();
    let save = cx.update(|window, _| {
        let tree = window.a11y_tree().expect("a frame drawn under a client");
        tree.nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Save"))
            .map(|(id, _)| *id)
            .expect("the save node")
    });
    cx.update(|window, cx| {
        window.a11y_perform(
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: save,
                data: None,
            },
            cx,
        )
    });
    assert_eq!(pressed.borrow().save.len(), 1);
}

#[gpui::test]
fn a_removed_window_sends_its_root_alone(cx: &mut TestAppContext) {
    let (_, cx) = controls(cx);
    let window = cx.update(|window, _| window.window_handle());
    cx.update(|window, _| {
        window.set_window_title("Panel");
        window.refresh();
    });
    cx.run_until_parked();
    let sent = cx.test_window(window).0.lock().a11y_last_update.clone();
    assert!(
        sent.is_some_and(|tree| tree.nodes.len() > 1),
        "a frame under a client sends the window's nodes"
    );

    let test_window = cx.test_window(window);
    cx.update(|window, _| window.remove_window());
    let sent = test_window
        .0
        .lock()
        .a11y_last_update
        .clone()
        .expect("an update at the close");
    assert_eq!(sent.nodes.len(), 1, "no node of the closed window is left");
    let (id, root) = &sent.nodes[0];
    assert_eq!(*id, sent.focus);
    assert_eq!(root.role(), Role::Window);
    assert_eq!(
        root.label(),
        Some("Panel"),
        "the root keeps the window's title"
    );
}

fn has_save(tree: &accesskit::TreeUpdate) -> bool {
    tree.nodes
        .iter()
        .any(|(_, node)| node.label() == Some("Save"))
}

fn first_read(cx: &mut TestAppContext, window: gpui::AnyWindowHandle) -> accesskit::TreeUpdate {
    let test_window = cx.test_window(window);
    test_window.simulate_accessibility_activation();
    let tree = test_window.0.lock().a11y_activation_tree.clone();
    tree.expect("the activation answers a tree")
}

#[gpui::test]
fn a_window_opened_after_a_client_read_answers_its_first_read_whole(cx: &mut TestAppContext) {
    let controls = |_: &mut Window, _: &mut Context<Controls>| Controls {
        pressed: Rc::default(),
    };

    // The app's first read: no window built a tree, so the root alone; the
    // next frame builds it.
    let first = cx.add_window(controls);
    cx.run_until_parked();
    let tree = first_read(cx, first.into());
    assert_eq!(
        tree.nodes.len(),
        1,
        "nothing was built before a client asked"
    );
    cx.run_until_parked();
    let sent = cx
        .test_window(first.into())
        .0
        .lock()
        .a11y_last_update
        .clone();
    assert!(
        sent.is_some_and(|tree| has_save(&tree)),
        "the next frame sends the tree"
    );

    // A window opened after it (a floating bar opened while a script reads the
    // app): its first frame builds the tree and holds it for its first read,
    // and sends nothing before.
    let second = cx.add_window(controls);
    cx.run_until_parked();
    assert!(
        cx.test_window(second.into())
            .0
            .lock()
            .a11y_last_update
            .is_none(),
        "no update before the adapter asked"
    );
    let tree = first_read(cx, second.into());
    assert!(
        has_save(&tree),
        "the first read of a later window holds its nodes"
    );

    // From then on its frames go to the adapter.
    second
        .update(cx, |_, window, _| window.refresh())
        .expect("the second window");
    cx.run_until_parked();
    let sent = cx
        .test_window(second.into())
        .0
        .lock()
        .a11y_last_update
        .clone();
    assert!(sent.is_some_and(|tree| has_save(&tree)));
}

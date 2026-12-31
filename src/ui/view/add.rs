use super::*;
use crate::ui::form::{self, Field, Protocol};
use gpui_kit::component::scroll::Scrollbar;

#[derive(Clone, Copy)]
enum Action {
    Node,
    Import,
    Subscribe,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Node => tr("添加节点", "Add node", "ノードを追加", "노드 추가"),
            Self::Import => tr("导入", "Import", "インポート", "가져오기"),
            Self::Subscribe => tr("订阅", "Subscribe", "購読", "구독"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Node => IconName::Plus,
            Self::Import => IconName::FolderOpen,
            Self::Subscribe => IconName::Inbox,
        }
    }
}

impl Dashboard {
    pub(super) fn add_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.extra.add_menu;
        // One continuous hover area keeps the dropdown open while crossing the gap.
        let mut anchor = column()
            .absolute()
            .top(px(14.))
            .right(px(24.))
            .w(px(if open { 158. } else { 32. }))
            .items_end()
            .id("node-add-menu")
            .occlude()
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                if v.extra.dialog.is_none() && v.extra.add_menu != *hovered {
                    v.extra.add_menu = *hovered;
                    cx.notify();
                }
            }))
            .child(
                button_base(true)
                    .size(px(32.))
                    .px(px(0.))
                    .id("node-add")
                    .role(Role::Button)
                    .aria_label(Action::Node.label())
                    .aria_expanded(open)
                    .child(glyph(IconName::Plus, 18., WHITE))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.extra.add_menu = true;
                        cx.notify();
                    })),
            );
        if open {
            let mut menu = column()
                .w_full()
                .mt(px(5.))
                .p(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(EDGE))
                .bg(rgb(SURFACE))
                .shadow_lg();
            for action in [Action::Node, Action::Import, Action::Subscribe] {
                menu = menu.child(
                    quiet()
                        .w_full()
                        .h(px(34.))
                        .justify_start()
                        .px(px(10.))
                        .gap(px(10.))
                        .id(("node-add-action", action as usize))
                        .role(Role::Button)
                        .aria_label(action.label())
                        .child(glyph(action.icon(), 15., ACCENT))
                        .child(text(action.label(), 13., INK))
                        .on_click(cx.listener(move |v, _, w, cx| v.add_action(action, w, cx))),
                );
            }
            anchor = anchor.child(menu);
        }
        anchor
    }

    fn add_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.extra.add_menu = false;
        self.pending_delete = None;
        window.focus(&self.focus, cx);
        let editor = match action {
            Action::Import => {
                self.import_file(window, cx);
                cx.notify();
                return;
            }
            Action::Subscribe => {
                let input = input_state("https://", "", false, window, cx);
                window.focus(&input.read(cx).focus_handle(cx), cx);
                Editor::Subscription(input)
            }
            Action::Node => {
                let mut form = NodeForm {
                    protocol: select_state(Protocol::ALL.to_vec(), window, cx),
                    controls: HashMap::new(),
                    scroll: ScrollHandle::new(),
                };
                form.update_fields(window, cx);
                if let Control::Input(input) = &form.controls[&Field::Address] {
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                }
                Editor::Node(form)
            }
        };
        self.extra.dialog = Some(AddDialog {
            editor,
            error: String::new(),
        });
        cx.notify();
    }

    pub(super) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extra.dialog = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.extra.dialog else {
            return;
        };
        let result = match &dialog.editor {
            Editor::Subscription(input) => {
                let url = input.read(cx).value();
                self.add_feed(url.trim(), cx)
            }
            Editor::Node(form) => form::link(form.protocol(cx), |f| form.value(f, cx))
                .and_then(|link| self.add_links(vec![link])),
        };
        if let Err(error) = result {
            if let Some(dialog) = &mut self.extra.dialog {
                dialog.error = error.to_string();
            }
            cx.notify();
            return;
        }
        self.clear_node_search(window, cx);
        self.close_dialog(window, cx);
    }

    pub(in crate::ui) fn clear_node_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.extra.query.is_empty() {
            self.extra.fields[SEARCH].update(cx, |field, cx| field.set_value("", window, cx));
        }
    }
}

pub(in crate::ui) struct AddDialog {
    editor: Editor,
    error: String,
}

enum Editor {
    Node(NodeForm),
    Subscription(Entity<InputState>),
}

struct NodeForm {
    protocol: Entity<SelectState<Vec<Protocol>>>,
    controls: HashMap<Field, Control>,
    scroll: ScrollHandle,
}

enum Control {
    Input(Entity<InputState>),
    Choice(Entity<SelectState<Vec<&'static str>>>),
}

impl SelectItem for Protocol {
    type Value = Self;
    fn value(&self) -> &Self {
        self
    }
    fn title(&self) -> SharedString {
        self.name().into()
    }
}

fn input_state(
    placeholder: &'static str,
    initial: &'static str,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<Dashboard>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(initial)
            .masked(masked)
    });
    cx.subscribe_in(
        &input,
        window,
        |v, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => v.submit_dialog(window, cx),
            InputEvent::Change => {
                if let Some(dialog) = &mut v.extra.dialog
                    && !dialog.error.is_empty()
                {
                    dialog.error.clear();
                    cx.notify();
                }
            }
            _ => {}
        },
    )
    .detach();
    input
}

fn select_state<T: SelectItem<Value = T> + Copy + PartialEq + 'static>(
    choices: Vec<T>,
    window: &mut Window,
    cx: &mut Context<Dashboard>,
) -> Entity<SelectState<Vec<T>>> {
    let state = cx.new(|cx| SelectState::new(choices, Some(IndexPath::new(0)), window, cx));
    cx.subscribe_in(&state, window, |v, _, _: &SelectEvent<Vec<T>>, w, cx| {
        if let Some(AddDialog {
            editor: Editor::Node(form),
            error,
        }) = &mut v.extra.dialog
        {
            error.clear();
            form.update_fields(w, cx);
            cx.notify();
        }
    })
    .detach();
    state
}

fn dropdown<T: SelectItem<Value = T> + Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    state: &Entity<SelectState<Vec<T>>>,
) -> impl IntoElement {
    Select::new(state)
        .id(id)
        .accessibility_label(label)
        .w_full()
        .h(px(32.))
        .menu_max_h(px(240.))
        .rounded(px(6.))
        .border_color(rgb(EDGE))
        .bg(rgb(SURFACE))
        .text_color(rgb(INK))
        .text_size(px(13.))
        .font_family(current().font())
}

fn labeled(label: &'static str, required: bool, control: impl IntoElement) -> Div {
    column()
        .min_w(px(0.))
        .flex_1()
        .gap(px(3.))
        .child(
            row()
                .gap(px(4.))
                .child(text(label, 12., MUTED))
                .children(required.then(|| text("*", 12., DANGER))),
        )
        .child(control)
}

impl NodeForm {
    fn protocol(&self, cx: &App) -> Protocol {
        self.protocol
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default()
    }

    fn value(&self, field: Field, cx: &App) -> String {
        match self.controls.get(&field) {
            Some(Control::Input(input)) => input.read(cx).value().to_string(),
            Some(Control::Choice(choice)) => choice
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(field.default_value())
                .to_owned(),
            None => field.default_value().to_owned(),
        }
    }

    fn fields(&self, cx: &App) -> Vec<Field> {
        form::fields(self.protocol(cx), |field| self.value(field, cx))
    }

    fn update_fields(&mut self, window: &mut Window, cx: &mut Context<Dashboard>) {
        for field in self.fields(cx) {
            self.controls.entry(field).or_insert_with(|| {
                if field.choices().is_empty() {
                    Control::Input(input_state(
                        field.placeholder(),
                        field.default_value(),
                        field.secret(),
                        window,
                        cx,
                    ))
                } else {
                    Control::Choice(select_state(field.choices().to_vec(), window, cx))
                }
            });
        }
    }

    fn field(&self, field: Field) -> Div {
        let label = field.label();
        let id = ("node-field", field as usize);
        match &self.controls[&field] {
            Control::Input(input) => {
                let control = Input::new(input).id(id).h(px(32.)).text_size(px(13.));
                let control = if field.secret() {
                    control.mask_toggle()
                } else {
                    control
                };
                labeled(label, field.required(), control)
            }
            Control::Choice(state) => labeled(label, field.required(), dropdown(id, label, state)),
        }
    }

    fn render(&self, cx: &App) -> Div {
        let protocol = tr("协议", "Protocol", "プロトコル", "프로토콜");
        let field_row = || row().flex_none().w_full().gap(px(16.));
        let mut rows = vec![
            field_row()
                .child(labeled(
                    protocol,
                    false,
                    dropdown("node-protocol", protocol, &self.protocol),
                ))
                .child(self.field(Field::Name)),
        ];
        let wide = |field| {
            matches!(
                field,
                Field::Uuid
                    | Field::Password
                    | Field::Method
                    | Field::PublicKey
                    | Field::ObfsPassword
            )
        };
        let mut fields = self
            .fields(cx)
            .into_iter()
            .filter(|f| *f != Field::Name)
            .peekable();
        while let Some(field) = fields.next() {
            let mut line = field_row().child(self.field(field));
            if !wide(field)
                && let Some(next) = fields.next_if(|f| !wide(*f))
            {
                line = line.child(self.field(next));
            }
            rows.push(line);
        }
        let height = (rows.len() as f32 * 63. - 10.).min(435.);
        column()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .child(
                column()
                    .size_full()
                    .gap(px(10.))
                    .px(px(20.))
                    .id("node-fields")
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
            .child(Scrollbar::vertical(&self.scroll))
    }
}

impl AddDialog {
    pub(super) fn render(&self, cx: &mut Context<Dashboard>) -> impl IntoElement {
        let (action, content, width) = match &self.editor {
            Editor::Subscription(input) => {
                let label = tr("订阅地址", "Subscription URL", "購読 URL", "구독 주소");
                (
                    Action::Subscribe,
                    column().px(px(20.)).child(labeled(
                        label,
                        true,
                        Input::new(input)
                            .id("subscription-url")
                            .h(px(34.))
                            .text_size(px(13.))
                            .mask_toggle(),
                    )),
                    480.,
                )
            }
            Editor::Node(form) => (Action::Node, form.render(cx), 576.),
        };
        let panel = column()
            .w(px(width))
            .py(px(20.))
            .gap(px(16.))
            .bg(rgb(SURFACE))
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(EDGE))
            .shadow_lg()
            .child(
                row()
                    .px(px(20.))
                    .gap(px(10.))
                    .child(glyph(action.icon(), 18., ACCENT))
                    .child(bold(action.label(), 17., INK)),
            )
            .child(content)
            .child(
                row()
                    .px(px(20.))
                    .gap(px(10.))
                    .child(
                        text(self.error.clone(), 12., DANGER)
                            .whitespace_normal()
                            .min_w(px(0.))
                            .flex_1(),
                    )
                    .child(pages::action(
                        "cancel-add",
                        tr("取消", "Cancel", "キャンセル", "취소"),
                        false,
                        cx,
                        Dashboard::close_dialog,
                    ))
                    .child(pages::action(
                        "confirm-add",
                        action.label(),
                        true,
                        cx,
                        Dashboard::submit_dialog,
                    )),
            );
        row()
            .absolute()
            .size_full()
            .justify_center()
            .bg(rgba(0x00000066))
            .id("add-dialog")
            .occlude()
            .tab_group()
            .aria_label(action.label())
            .child(panel)
    }
}

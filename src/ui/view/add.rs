use super::*;
use crate::engine::Core;
use crate::ui::form::{self, Field, Protocol};
use gpui_kit::component::{
    input::{Textarea, TextareaState},
    scroll::Scrollbar,
};

#[derive(Clone, Copy)]
enum Action {
    Node(Protocol),
    Import,
    Subscribe,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Node(_) => tr("添加节点", "Add node", "ノードを追加", "노드 추가"),
            Self::Import => tr("导入", "Import", "インポート", "가져오기"),
            Self::Subscribe => tr("订阅", "Subscribe", "購読", "구독"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Node(_) => IconName::Plus,
            Self::Import => IconName::FolderOpen,
            Self::Subscribe => IconName::Inbox,
        }
    }
}

impl Dashboard {
    pub(super) fn add_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.extra.add_menu;
        let add_node = Action::Node(Protocol::default());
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
                    .aria_label(add_node.label())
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
            for (i, action) in [add_node, Action::Import, Action::Subscribe]
                .into_iter()
                .enumerate()
            {
                menu = menu.child(
                    quiet()
                        .w_full()
                        .h(px(34.))
                        .justify_start()
                        .px(px(10.))
                        .gap(px(10.))
                        .id(("node-add-action", i))
                        .role(Role::Button)
                        .aria_label(action.label())
                        .child(glyph(action.icon(), 15., ACCENT))
                        .child(text(action.label(), 13., INK))
                        .on_click(cx.listener(move |v, _, w, cx| v.add_action(action, w, cx))),
                );
            }
            for core in [Core::Xray, Core::SingBox] {
                menu = menu.child(
                    row()
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .child(bold(core.name(), 12., MUTED))
                        .child(div().flex_1().h(px(1.)).bg(rgb(LINE))),
                );
                for protocol in Protocol::ALL.into_iter().filter(|p| p.core() == core) {
                    menu = menu.child(
                        quiet()
                            .w_full()
                            .h(px(30.))
                            .justify_start()
                            .px(px(20.))
                            .id(("node-add-protocol", protocol as usize))
                            .role(Role::Button)
                            .aria_label(protocol.name())
                            .child(text(protocol.name(), 13., INK))
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.add_action(Action::Node(protocol), w, cx)
                            })),
                    );
                }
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
            Action::Node(protocol) => {
                let link = cx.new(|cx| {
                    TextareaState::new(window, cx).rows(2).placeholder(tr(
                        "复制链接自动识别",
                        "Paste a link to auto-detect the protocol",
                        "リンクを貼り付けて自動認識",
                        "링크를 붙여넣으면 자동 인식",
                    ))
                });
                cx.subscribe_in(&link, window, |v, input, event: &InputEvent, w, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value();
                        v.fill_node(&value, false, w, cx);
                    }
                })
                .detach();
                window.focus(&link.read(cx).focus_handle(cx), cx);
                let mut form = NodeForm {
                    link,
                    source: LinkSource::Manual,
                    protocol: select_state(Protocol::ALL.to_vec(), &protocol, window, cx),
                    controls: HashMap::new(),
                    scroll: ScrollHandle::new(),
                };
                form.update_fields(window, cx);
                Editor::Node(form)
            }
        };
        self.extra.dialog = Some(AddDialog {
            editor,
            error: String::new(),
        });
        cx.notify();
    }

    fn fill_node(
        &mut self,
        value: &str,
        pasted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(AddDialog {
            editor: Editor::Node(form),
            error,
        }) = &mut self.extra.dialog
        else {
            return;
        };
        let value = value.trim();
        error.clear();
        form.source = if value.is_empty() {
            LinkSource::Manual
        } else {
            match form::parse_link(value) {
                Ok((protocol, values)) => {
                    form.protocol
                        .update(cx, |s, cx| s.set_selected_value(&protocol, window, cx));
                    form.controls = values
                        .into_iter()
                        .map(|(field, value)| (field, Control::new(field, value, window, cx)))
                        .collect();
                    form.update_fields(window, cx);
                    LinkSource::Parsed(value.to_owned())
                }
                Err(err) => {
                    *error = err.to_string();
                    LinkSource::Invalid
                }
            }
        };
        if pasted {
            form.clear_link(window, cx);
        }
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
            Editor::Node(form) => {
                // Preserve the same catalog identity as importing this link from a file.
                let link = match &form.source {
                    LinkSource::Parsed(link) => Ok(link.clone()),
                    LinkSource::Manual => form::link(form.protocol(cx), |f| form.value(f, cx)),
                    LinkSource::Invalid => return,
                };
                link.and_then(|link| self.add_links(vec![link]))
            }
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
    link: Entity<TextareaState>,
    source: LinkSource,
    protocol: Entity<SelectState<Vec<Protocol>>>,
    controls: HashMap<Field, Control>,
    scroll: ScrollHandle,
}

enum LinkSource {
    Manual,
    Parsed(String),
    Invalid,
}

enum Control {
    Input(Entity<InputState>),
    Choice(Entity<SelectState<Vec<&'static str>>>),
}

impl Control {
    fn new(field: Field, value: String, window: &mut Window, cx: &mut Context<Dashboard>) -> Self {
        let choices = field.choices();
        if choices.is_empty() {
            Self::Input(input_state(
                field.placeholder(),
                value,
                field.secret(),
                window,
                cx,
            ))
        } else {
            Self::Choice(select_state(choices.to_vec(), &value, window, cx))
        }
    }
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
    initial: impl Into<SharedString>,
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
                if let Some(dialog) = &mut v.extra.dialog {
                    if let Editor::Node(form) = &mut dialog.editor {
                        form.edit(window, cx);
                    }
                    if dialog.error.is_empty() {
                        return;
                    }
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

fn select_state<T, V: ?Sized>(
    choices: Vec<T>,
    selected: &V,
    window: &mut Window,
    cx: &mut Context<Dashboard>,
) -> Entity<SelectState<Vec<T>>>
where
    T: SelectItem<Value = T> + Copy + PartialEq + PartialEq<V> + 'static,
{
    let selected = choices
        .iter()
        .position(|item| item == selected)
        .unwrap_or_default();
    let state = cx.new(|cx| SelectState::new(choices, Some(IndexPath::new(selected)), window, cx));
    cx.subscribe_in(&state, window, |v, _, _: &SelectEvent<Vec<T>>, w, cx| {
        if let Some(AddDialog {
            editor: Editor::Node(form),
            error,
        }) = &mut v.extra.dialog
        {
            error.clear();
            form.edit(w, cx);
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
    fn clear_link(&self, window: &mut Window, cx: &mut Context<Dashboard>) {
        self.link
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Dashboard>) {
        if !matches!(self.source, LinkSource::Manual) {
            self.source = LinkSource::Manual;
            self.clear_link(window, cx);
        }
    }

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
                Control::new(field, field.default_value().to_owned(), window, cx)
            });
        }
    }

    fn field(&self, field: Field, protocol: Protocol) -> Div {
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
                labeled(label, field.required(protocol), control)
            }
            Control::Choice(state) => {
                labeled(label, field.required(protocol), dropdown(id, label, state))
            }
        }
    }

    fn render(&self, cx: &Context<Dashboard>) -> Div {
        const ROW_GAP: f32 = 10.;
        const LINK_GAP: f32 = 20.;
        const LINK_HEIGHT: f32 = 52.;
        // Leave room inside the scroll clip for the last input's focus ring.
        const FOCUS_PADDING: f32 = 4.;
        let link = tr("节点链接", "Node link", "ノードリンク", "노드 링크");
        let paste = cx.listener(|v, value: &str, w, cx| v.fill_node(value, true, w, cx));
        let protocol_label = tr("协议", "Protocol", "プロトコル", "프로토콜");
        let protocol = self.protocol(cx);
        let field = |field| self.field(field, protocol);
        let field_row = || row().flex_none().w_full().gap(px(16.));
        let mut rows = vec![
            field_row().mb(px(LINK_GAP - ROW_GAP)).child(labeled(
                link,
                false,
                Textarea::new(&self.link)
                    .aria_label(link)
                    .accessibility_id("node-link")
                    .h(px(LINK_HEIGHT))
                    .text_size(px(13.))
                    .on_paste(move |item, window, cx| {
                        let Some(value) = item.text() else {
                            return false;
                        };
                        // Keep credentials out of the visible text and undo history.
                        paste(&value, window, cx);
                        true
                    }),
            )),
            field_row()
                .child(labeled(
                    protocol_label,
                    false,
                    dropdown("node-protocol", protocol_label, &self.protocol),
                ))
                .child(field(Field::Name)),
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
        while let Some(first) = fields.next() {
            let mut line = field_row().child(field(first));
            if !wide(first)
                && let Some(next) = fields.next_if(|f| !wide(*f))
            {
                line = line.child(field(next));
            }
            rows.push(line);
        }
        // Each label and its gap take 21 px. Only the first row has a taller input.
        let fields_height = (rows.len() - 1) as f32 * (53. + ROW_GAP) - ROW_GAP;
        let height = (21. + LINK_HEIGHT + LINK_GAP + fields_height).min(470.) + FOCUS_PADDING;
        column()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .child(
                column()
                    .size_full()
                    .gap(px(ROW_GAP))
                    .px(px(20.))
                    .pb(px(FOCUS_PADDING))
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
            Editor::Node(form) => (Action::Node(form.protocol(cx)), form.render(cx), 576.),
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

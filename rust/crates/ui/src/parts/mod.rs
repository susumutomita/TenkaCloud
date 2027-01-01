//! What screens are made of: the elements and classes of Cloudscape, the design system of the AWS
//! console, on elements of HTML that a browser already knows how to announce.

mod choice;
mod fields;
mod menu;
mod popup;

use leptos::html;
use leptos::prelude::*;

use crate::browser;
use crate::cloudscape as cs;
use crate::cloudscape::svg;
use crate::i18n::use_t;

pub use choice::{Choice, Several, Tokens};
pub(crate) use fields::named;
pub use fields::{Area, Check, Field, Line, Radios, Segments, Toggle};
pub use menu::Menu;

/// The names of all classes of one element. An empty one does not count.
pub fn classes<const N: usize>(names: [&str; N]) -> String {
    let names = names.into_iter().filter(|name| !name.is_empty());
    names.collect::<Vec<_>>().join(" ")
}

/// How good the news is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Info,
    Good,
    Warning,
    Bad,
    Quiet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    Small,
    #[default]
    Normal,
    /// For the heading of a frame.
    Medium,
}

/// A small drawing, for the eyes only.
#[component]
pub fn Icon(
    /// One of `svg`.
    of: &'static str,
    #[prop(optional, into)] class: String,
    #[prop(optional)] size: Size,
) -> impl IntoView {
    let [size, height] = match size {
        Size::Small => [cs::icon::SIZE_SMALL, cs::icon::SIZE_SMALL_MAPPED_HEIGHT],
        Size::Normal => [cs::icon::SIZE_NORMAL, cs::icon::SIZE_NORMAL_MAPPED_HEIGHT],
        Size::Medium => [cs::icon::SIZE_MEDIUM, cs::icon::SIZE_MEDIUM_MAPPED_HEIGHT],
    };
    let class = classes([
        &class,
        cs::icon::ICON,
        height,
        size,
        cs::icon::VARIANT_NORMAL,
    ]);
    view! { <span class=class aria-hidden="true" inner_html=of></span> }
}

/// Something goes on.
#[component]
pub fn Spinner(
    #[prop(optional, into)] class: String,
    /// In something that cannot be used meanwhile.
    #[prop(optional)]
    off: bool,
) -> impl IntoView {
    let variant = if off {
        cs::spinner::VARIANT_DISABLED
    } else {
        cs::spinner::VARIANT_NORMAL
    };
    let class = classes([&class, cs::spinner::ROOT, cs::spinner::SIZE_NORMAL, variant]);
    view! {
        <span class=class aria-hidden="true">
            <span class=classes([cs::spinner::CIRCLE, cs::spinner::CIRCLE_LEFT])></span>
            <span class=classes([cs::spinner::CIRCLE, cs::spinner::CIRCLE_RIGHT])></span>
        </span>
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    Primary,
    /// A text without a frame.
    Plain,
    /// In the middle of a sentence.
    Inline,
    /// Nothing but an icon.
    Icon,
}

impl Kind {
    fn class(self) -> &'static str {
        match self {
            Self::Normal => cs::button::VARIANT_NORMAL,
            Self::Primary => cs::button::VARIANT_PRIMARY,
            Self::Plain => cs::button::VARIANT_LINK,
            Self::Inline => cs::button::VARIANT_INLINE_LINK,
            Self::Icon => cs::button::VARIANT_ICON,
        }
    }

    /// The looks of a button for a link.
    pub fn of_link(self) -> String {
        classes([cs::button::BUTTON, self.class(), cs::button::LINK])
    }
}

#[component]
pub fn Button(
    #[prop(optional)] kind: Kind,
    /// One of `svg`, in front of the text.
    #[prop(optional)]
    icon: Option<&'static str>,
    /// Nobody can press it at the moment.
    #[prop(optional, into)]
    off: Signal<bool>,
    /// What it started is still going on.
    #[prop(optional, into)]
    busy: Signal<bool>,
    /// What it does, when its text does not say so.
    #[prop(optional, into)]
    label: Option<Signal<String>>,
    /// Submits the form around it.
    #[prop(optional)]
    submits: bool,
    #[prop(optional, into)] press: Option<Callback<()>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let is_off = move || off.get() || busy.get();
    let empty = if children.is_some() {
        ""
    } else {
        cs::button::BUTTON_NO_TEXT
    };
    let class = move || {
        let off = if is_off() { cs::button::DISABLED } else { "" };
        classes([cs::button::BUTTON, kind.class(), empty, off])
    };
    let sign = move || {
        let class = classes([cs::button::ICON, cs::button::ICON_LEFT]);
        if busy.get() {
            Some(view! { <Spinner class=class off=true /> }.into_any())
        } else {
            icon.map(|icon| view! { <Icon of=icon class=class /> }.into_any())
        }
    };
    view! {
        <button
            type=if submits { "submit" } else { "button" }
            class=class
            aria-label=label
            disabled=is_off
            aria-busy=move || busy.get().then_some("true")
            on:click=move |_| {
                if let Some(press) = press {
                    press.run(());
                }
            }
        >
            {sign}
            {children
                .map(|children| {
                    view! { <span>{children()}</span> }
                })}
        </button>
    }
}

/// Closes the part that it belongs to.
#[component]
fn Close(press: Callback<()>) -> impl IntoView {
    let t = use_t();
    let class = classes([
        cs::button::BUTTON,
        cs::button::VARIANT_ICON,
        cs::button::BUTTON_NO_TEXT,
    ]);
    let icon = classes([cs::button::ICON, cs::button::ICON_LEFT]);
    view! {
        <button
            type="button"
            class=class
            aria-label=t.at("parts.close")
            on:click=move |_| press.run(())
        >
            <Icon of=svg::CLOSE class=icon />
        </button>
    }
}

/// Something said to whoever looks at the screen.
struct Message {
    tone: Tone,
    title: Option<AnyView>,
    action: Option<AnyView>,
    close: Option<Callback<()>>,
    inside: AnyView,
}

fn message(message: Message) -> AnyView {
    // Bad news interrupts whoever listens to the page; the rest waits.
    let role = match message.tone {
        Tone::Bad => "alert",
        _ => "status",
    };
    let (look, icon) = match message.tone {
        Tone::Info | Tone::Quiet => (cs::alert::TYPE_INFO, svg::STATUS_INFO),
        Tone::Good => (cs::alert::TYPE_SUCCESS, svg::STATUS_POSITIVE),
        Tone::Warning => (cs::alert::TYPE_WARNING, svg::STATUS_WARNING),
        Tone::Bad => (cs::alert::TYPE_ERROR, svg::STATUS_NEGATIVE),
    };
    let title = message
        .title
        .map(|title| view! { <div class=cs::alert::HEADER>{title}</div> });
    let action = message.action.map(|action| {
        let class = classes([cs::alert::actions_wrapper::ROOT, cs::alert::ACTION]);
        view! { <div class=class>{action}</div> }
    });
    let close = message.close.map(|close| {
        view! {
            <div class=cs::alert::DISMISS>
                <Close press=close />
            </div>
        }
    });
    view! {
        <div class=cs::alert::ROOT role=role>
            <div class="awsui-context-alert">
                <div class=classes([cs::alert::ALERT, look])>
                    <div class=cs::alert::ALERT_WRAPPER>
                        <div class=cs::alert::ALERT_FOCUS_WRAPPER>
                            <div class=classes([cs::alert::ICON, cs::alert::TEXT])>
                                <Icon of=icon />
                            </div>
                            <div class=classes([cs::alert::MESSAGE, cs::alert::TEXT])>
                                {title} <div class="stack xs">{message.inside}</div>
                            </div>
                        </div>
                        {action}
                    </div>
                    {close}
                </div>
            </div>
        </div>
    }
    .into_any()
}

/// A message that belongs to a part of the screen.
#[component]
pub fn Notice(
    #[prop(optional)] tone: Tone,
    #[prop(optional, into)] title: Option<Signal<String>>,
    /// What to press, beside the message.
    #[prop(optional, into)]
    action: Option<ViewFn>,
    #[prop(optional, into)] close: Option<Callback<()>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    message(Message {
        tone,
        title: title.map(IntoAny::into_any),
        action: action.map(|action| (move || action.run()).into_any()),
        close,
        inside: children.map(|children| children()).into_any(),
    })
}

/// What went wrong, and the way to try again.
#[component]
pub fn ErrorNotice(
    #[prop(into)] title: String,
    #[prop(optional, into)] hint: String,
    #[prop(optional)] causes: Vec<String>,
    /// The text of the button and what it does.
    #[prop(optional)]
    retry: Option<(String, Callback<()>)>,
) -> impl IntoView {
    let t = use_t();
    let causes = (!causes.is_empty()).then(|| {
        let cause = |cause| view! { <li>{cause}</li> };
        view! {
            <div>
                <strong>{t.text("parts.causes")}</strong>
                <ul>{causes.into_iter().map(cause).collect_view()}</ul>
            </div>
        }
    });
    let again = |(label, retry)| view! { <Button press=retry>{label}</Button> }.into_any();
    let inside = view! {
        {(!hint.is_empty()).then(|| view! { <p>{hint}</p> })}
        {causes}
    };
    message(Message {
        tone: Tone::Bad,
        title: Some(title.into_any()),
        action: retry.map(again),
        close: None,
        inside: inside.into_any(),
    })
}

/// A heading, what is said below it and what is pressed beside it.
struct Heading {
    /// 1 for the whole screen, 2 for a frame and 3 for a part of one.
    level: u8,
    text: AnyView,
    /// How many there are.
    count: Option<Signal<String>>,
    about: Option<Signal<String>>,
    actions: Option<AnyView>,
}

fn heading(it: Heading) -> AnyView {
    let [root, title, heading, text, beside, below] = match it.level {
        1 => [
            cs::header::ROOT_VARIANT_H1,
            cs::header::TITLE_VARIANT_H1,
            cs::header::HEADING_VARIANT_H1,
            cs::header::HEADING_TEXT_VARIANT_H1,
            cs::header::ACTIONS_VARIANT_H1,
            cs::header::DESCRIPTION_VARIANT_H1,
        ],
        2 => [
            cs::header::ROOT_VARIANT_H2,
            cs::header::TITLE_VARIANT_H2,
            cs::header::HEADING_VARIANT_H2,
            cs::header::HEADING_TEXT_VARIANT_H2,
            cs::header::ACTIONS_VARIANT_H2,
            cs::header::DESCRIPTION_VARIANT_H2,
        ],
        _ => [
            cs::header::ROOT_VARIANT_H3,
            cs::header::TITLE_VARIANT_H3,
            cs::header::HEADING_VARIANT_H3,
            cs::header::HEADING_TEXT_VARIANT_H3,
            cs::header::ACTIONS_VARIANT_H3,
            cs::header::DESCRIPTION_VARIANT_H3,
        ],
    };
    let refresh = cs::header::REFRESH;
    let when = |so: bool, class| if so { class } else { "" };
    let root = classes([
        cs::header::ROOT,
        root,
        refresh,
        when(it.actions.is_none(), cs::header::ROOT_NO_ACTIONS),
        when(it.about.is_some(), cs::header::ROOT_HAS_DESCRIPTION),
    ]);
    let main = classes([
        cs::header::MAIN,
        when(it.level == 1, cs::header::MAIN_VARIANT_H1),
        refresh,
    ]);
    let count = |count| view! { <span class=cs::header::COUNTER>" " {count}</span> };
    let inside = view! {
        <span class=text>{it.text}</span>
        {it.count.map(count)}
    };
    let class = classes([cs::header::HEADING, heading]);
    let heading = match it.level {
        1 => view! { <h1 class=class>{inside}</h1> }.into_any(),
        2 => view! { <h2 class=class>{inside}</h2> }.into_any(),
        _ => view! { <h3 class=class>{inside}</h3> }.into_any(),
    };
    let actions = it.actions.map(|actions| {
        let class = classes([
            cs::header::ACTIONS,
            beside,
            refresh,
            cs::header::ACTIONS_CENTERED,
        ]);
        view! {
            <div class=class>
                <div class="row">{actions}</div>
            </div>
        }
    });
    let about = it.about.map(|about| {
        let class = classes([cs::header::DESCRIPTION, below, refresh]);
        // What it is about may become known later.
        move || {
            let is_there = !about.with(String::is_empty);
            is_there.then(|| view! { <p class=class.clone()>{about}</p> })
        }
    });
    view! {
        <div class=root>
            <div class=main>
                <div class=classes([cs::header::TITLE, title, refresh])>{heading}</div>
                {actions}
            </div>
            {about}
        </div>
    }
    .into_any()
}

/// The title of a screen.
#[component]
pub fn Title(
    #[prop(into)] text: Signal<String>,
    /// How many there are.
    #[prop(optional, into)]
    count: Option<Signal<String>>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    /// Buttons beside the title.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    heading(Heading {
        level: 1,
        text: text.into_any(),
        count,
        about,
        actions: children.map(|children| children().into_any()),
    })
}

/// The heading of a part of a frame.
#[component]
pub fn Subtitle(
    #[prop(into)] text: Signal<String>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    /// Buttons beside it.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    heading(Heading {
        level: 3,
        text: text.into_any(),
        count: None,
        about,
        actions: children.map(|children| children().into_any()),
    })
}

/// A frame around something, with what stands above it.
fn frame(head: Option<AnyView>, inside: AnyView) -> AnyView {
    let root = classes([
        cs::container::ROOT,
        cs::container::VARIANT_DEFAULT,
        cs::container::REFRESH,
    ]);
    view! {
        <section class=root>
            <div class=cs::container::CONTENT_WRAPPER>
                {head} <div class=cs::container::CONTENT>{inside}</div>
            </div>
        </section>
    }
    .into_any()
}

/// A framed part of a screen with a heading.
#[component]
pub fn Panel(
    #[prop(optional, into)] title: Option<Signal<String>>,
    #[prop(optional, into)] count: Option<Signal<String>>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    #[prop(optional, into)] actions: Option<ViewFn>,
    /// What is inside goes up to the edges, as a table does.
    #[prop(optional)]
    bare: bool,
    /// It stands inside another one.
    #[prop(optional)]
    minor: bool,
    /// Its title is the name of something in a program.
    #[prop(optional)]
    code: bool,
    children: Children,
) -> impl IntoView {
    let when = |so: bool, class| if so { class } else { "" };
    let inner = classes([
        cs::container::CONTENT_INNER,
        when(!bare, cs::container::WITH_PADDINGS),
        when(!bare, if minor { "stack s" } else { "stack" }),
        when(title.is_some(), cs::container::WITH_HEADER),
    ]);
    let head = title.map(|title| {
        let head = heading(Heading {
            level: if minor { 3 } else { 2 },
            text: match code {
                true => view! { <code>{title}</code> }.into_any(),
                false => title.into_any(),
            },
            count,
            about,
            actions: actions.map(|actions| (move || actions.run()).into_any()),
        });
        let class = classes([
            cs::container::REFRESH,
            cs::container::HEADER,
            cs::container::WITH_PADDINGS,
        ]);
        view! { <div class=class>{head}</div> }.into_any()
    });
    frame(
        head,
        view! { <div class=inner>{children()}</div> }.into_any(),
    )
}

/// How a part that can be opened looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fold {
    /// Between other parts of a frame.
    #[default]
    Plain,
    /// With small letters, for what few need.
    Footer,
    /// A frame of its own.
    Frame,
}

/// The heading that opens and closes a part.
fn fold(
    opened: RwSignal<bool>,
    look: Fold,
    title: AnyView,
    about: Option<Signal<String>>,
) -> AnyView {
    let toggle = move || opened.update(|opened| *opened = !*opened);
    let when = |so: bool, class| if so { class } else { "" };
    let is_frame = look == Fold::Frame;
    let size = if is_frame { Size::Medium } else { Size::Normal };
    let icon = move || {
        let class = classes([
            cs::expandable_section::ICON_POSITION,
            cs::expandable_section::ICON,
            when(opened.get(), cs::expandable_section::EXPANDED),
        ]);
        view! { <Icon of=svg::CARET_DOWN_FILLED class=class size=size /> }
    };
    let button = classes([
        cs::expandable_section::EXPAND_BUTTON,
        match is_frame {
            true => cs::expandable_section::HEADER_CONTAINER_BUTTON,
            false => cs::expandable_section::HEADER_BUTTON,
        },
    ]);
    let place = classes([
        cs::expandable_section::ICON_CONTAINER,
        when(is_frame, cs::expandable_section::ICON_CONTAINER_CONTAINER),
    ]);
    let button = view! {
        <span
            class=button
            role="button"
            tabindex="0"
            aria-expanded=move || if opened.get() { "true" } else { "false" }
            on:keydown=move |event| {
                if matches!(&*event.key(), "Enter" | " ") {
                    event.prevent_default();
                    toggle();
                }
            }
        >
            <span class=place>{icon}</span>
            <span>{title}</span>
        </span>
    };
    let (variant, inside) = match look {
        Fold::Plain | Fold::Footer => {
            let variant = match look {
                Fold::Plain => cs::expandable_section::WRAPPER_DEFAULT,
                _ => cs::expandable_section::WRAPPER_FOOTER,
            };
            let inside = view! {
                <div class=cs::expandable_section::HEADER_CONTENT>
                    <div class=cs::expandable_section::HEADER_WRAPPER>{button}</div>
                </div>
            };
            (variant, inside.into_any())
        }
        Fold::Frame => {
            let inside = heading(Heading {
                level: 2,
                text: button.into_any(),
                count: None,
                about,
                actions: None,
            });
            (cs::expandable_section::WRAPPER_CONTAINER, inside)
        }
    };
    let class = move || {
        let opened = opened.get();
        classes([
            when(is_frame, cs::expandable_section::HEADER_CONTAINER),
            "awsui-screenreader-text",
            cs::expandable_section::WRAPPER,
            variant,
            cs::expandable_section::CLICK_TARGET,
            match opened {
                true => cs::expandable_section::WRAPPER_EXPANDED,
                false => cs::expandable_section::WRAPPER_NOT_EXPANDED_WITHOUT_ACTIONS,
            },
            when(opened, cs::expandable_section::EXPANDED),
        ])
    };
    view! {
        <div class=class on:click=move |_| toggle()>
            {inside}
        </div>
    }
    .into_any()
}

/// What the heading opens. In a menu, it has no room around it.
fn folded(opened: RwSignal<bool>, look: Fold, bare: bool, inside: AnyView) -> AnyView {
    let when = |so: bool, class| if so { class } else { "" };
    let bare = when(bare, cs::expandable_section::DISABLE_CONTENT_PADDINGS);
    let body = match look {
        Fold::Plain => cs::expandable_section::CONTENT_INNER_BODY_DEFAULT,
        Fold::Footer => cs::expandable_section::CONTENT_INNER_BODY_FOOTER,
        Fold::Frame => cs::expandable_section::CONTENT_INNER_BODY_CONTAINER,
    };
    let content = move || {
        let expanded = when(opened.get(), cs::expandable_section::CONTENT_EXPANDED);
        classes([cs::expandable_section::CONTENT, expanded, bare])
    };
    view! {
        <div class=content>
            <div class=classes([body, bare])>{inside}</div>
        </div>
    }
    .into_any()
}

/// What a visitor can open when it is needed.
#[component]
pub fn More(
    #[prop(into)] title: Signal<String>,
    /// Below the title of a frame.
    #[prop(optional, into)]
    about: Option<Signal<String>>,
    #[prop(optional)] look: Fold,
    #[prop(optional)] open: bool,
    #[prop(optional)] expanded: Option<RwSignal<bool>>,
    children: Children,
) -> impl IntoView {
    let opened = expanded.unwrap_or_else(|| RwSignal::new(open));
    let head = fold(opened, look, title.into_any(), about);
    let inside = view! { <div class="stack">{children()}</div> }.into_any();
    let inside = folded(opened, look, false, inside);
    let root = cs::expandable_section::ROOT;
    match look {
        Fold::Frame => {
            let class = move || {
                let hidden = if opened.get() {
                    ""
                } else {
                    cs::container::WITH_HIDDEN_CONTENT
                };
                classes([cs::container::REFRESH, cs::container::HEADER, hidden])
            };
            let head = view! { <div class=class>{head}</div> };
            frame(Some(head.into_any()), inside)
        }
        _ => view! { <div class=root>{head} {inside}</div> }.into_any(),
    }
}

/// A part of a menu that can be closed.
pub(crate) fn section(title: AnyView, inside: AnyView) -> AnyView {
    let opened = RwSignal::new(true);
    let class = classes([
        cs::side_navigation::SECTION,
        cs::side_navigation::REFRESH,
        cs::expandable_section::ROOT,
    ]);
    view! {
        <div class=class>
            {fold(opened, Fold::Footer, title, None)} {folded(opened, Fold::Footer, true, inside)}
        </div>
    }
    .into_any()
}

#[component]
pub fn Badge(#[prop(optional)] tone: Tone, children: Children) -> impl IntoView {
    let color = match tone {
        Tone::Info => cs::badge::BADGE_COLOR_BLUE,
        Tone::Good => cs::badge::BADGE_COLOR_GREEN,
        Tone::Warning => cs::badge::BADGE_COLOR_SEVERITY_MEDIUM,
        Tone::Bad => cs::badge::BADGE_COLOR_RED,
        Tone::Quiet => cs::badge::BADGE_COLOR_GREY,
    };
    view! { <span class=classes([cs::badge::BADGE, color])>{children()}</span> }
}

/// How something is at the moment, with a mark for those who do not tell colors apart.
#[component]
pub fn Status(
    #[prop(optional)] tone: Tone,
    /// It is still changing.
    #[prop(optional)]
    moving: bool,
    children: Children,
) -> impl IntoView {
    let (color, icon) = match (moving, tone) {
        (true, _) => (
            cs::status_indicator::STATUS_IN_PROGRESS,
            svg::STATUS_IN_PROGRESS,
        ),
        (_, Tone::Info) => (cs::status_indicator::STATUS_INFO, svg::STATUS_INFO),
        (_, Tone::Good) => (cs::status_indicator::STATUS_SUCCESS, svg::STATUS_POSITIVE),
        (_, Tone::Warning) => (cs::status_indicator::STATUS_WARNING, svg::STATUS_WARNING),
        (_, Tone::Bad) => (cs::status_indicator::STATUS_ERROR, svg::STATUS_NEGATIVE),
        (_, Tone::Quiet) => (cs::status_indicator::STATUS_STOPPED, svg::STATUS_STOPPED),
    };
    let inner = classes([
        cs::status_indicator::CONTAINER,
        cs::status_indicator::DISPLAY_INLINE_BLOCK,
    ]);
    view! {
        <span class=classes([cs::status_indicator::ROOT, color])>
            <span class=inner>
                <span class=cs::status_indicator::ICON>
                    <Icon of=icon />
                </span>
                <span>{children()}</span>
            </span>
        </span>
    }
}

#[component]
pub fn Loading(#[prop(optional, into)] text: Option<Signal<String>>) -> impl IntoView {
    let text = text.unwrap_or_else(|| use_t().at("parts.loading"));
    view! {
        <p class="loading" role="status">
            <Spinner />
            " "
            {text}
        </p>
    }
}

/// There is nothing here, and what that means.
#[component]
pub fn Empty(
    #[prop(into)] title: String,
    #[prop(optional, into)] about: String,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <div class="empty">
            <h3>{title}</h3>
            {(!about.is_empty()).then(|| view! { <p>{about}</p> })}
            {children.map(|children| children())}
        </div>
    }
}

/// Says in small letters that there is nothing here, and why.
#[component]
pub fn Nothing(#[prop(into)] title: String, #[prop(into)] about: String) -> impl IntoView {
    view! {
        <div class="nothing">
            <strong>{title}</strong>
            <p class="faint small">{about}</p>
        </div>
    }
}

/// Things side by side, with lines between the columns where there is room for them.
#[component]
pub fn Columns(#[prop(default = 2)] count: usize, children: Children) -> impl IntoView {
    view! {
        <div class="columns" data-columns=count style=format!("--count: {count}")>
            <div>{children()}</div>
        </div>
    }
}

/// What something is called, and below it how it is and what can be done about it.
#[component]
pub fn Fact(#[prop(into)] label: Signal<String>, children: Children) -> impl IntoView {
    let id = fields::fresh();
    view! {
        <div role="group" aria-labelledby=id.clone()>
            <div class=cs::key_value_pairs::KEY_LABEL id=id.clone()>
                {label}
            </div>
            <div class="stack xs">{children()}</div>
        </div>
    }
}

/// Names and values side by side, with lines between the columns.
#[component]
pub fn Pairs(
    /// How many columns there are at most.
    #[prop(default = 3)]
    columns: usize,
    /// They stand as [`Columns`] do, which takes more room for each.
    #[prop(optional)]
    apart: bool,
    items: Vec<(String, AnyView)>,
) -> impl IntoView {
    let item = |(name, value)| {
        view! {
            <div>
                <dt class=cs::key_value_pairs::TERM>
                    <div class=cs::key_value_pairs::KEY_LABEL>{name}</div>
                </dt>
                <dd class=cs::key_value_pairs::DETAIL>{value}</dd>
            </div>
        }
    };
    view! {
        <div
            class=if apart { "columns" } else { "columns pairs" }
            data-columns=columns
            style=format!("--count: {columns}")
        >
            <dl>{items.into_iter().map(item).collect_view()}</dl>
        </div>
    }
}

/// A question or a form that has to be finished or closed before anything else.
#[component]
pub fn Dialog(
    #[prop(into)] title: Signal<String>,
    #[prop(into)] open: Signal<bool>,
    #[prop(into)] close: Callback<()>,
    #[prop(optional)] wide: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let element = NodeRef::<html::Dialog>::new();
    let children = StoredValue::new(children);
    Effect::new(move || {
        if let Some(dialog) = element.get() {
            // The browser keeps the focus inside and gives it back afterwards.
            if open.get() && !dialog.open() {
                let _ = dialog.show_modal();
            } else if !open.get() && dialog.open() {
                dialog.close();
            }
        }
    });
    let refresh = cs::modal::REFRESH;
    let root = move || {
        let hidden = if open.get() { "" } else { cs::modal::HIDDEN };
        classes([cs::modal::ROOT, refresh, "dialog", hidden])
    };
    let width = if wide {
        cs::modal::LARGE
    } else {
        cs::modal::MEDIUM
    };
    let head = classes([cs::header::MAIN, cs::header::REFRESH, cs::header::NO_WRAP]);
    // What is pressed outside of the sheet closes it, unless the press began inside.
    let outside = RwSignal::new(false);
    let is_outside = move |event: &leptos::ev::MouseEvent| event.target() == event.current_target();
    view! {
        <dialog
            node_ref=element
            class=root
            aria-label=title
            on:cancel=move |event: leptos::ev::Event| {
                event.prevent_default();
                close.run(());
            }
            on:mousedown=move |event| outside.set(is_outside(&event))
            on:click=move |event| {
                if outside.get_untracked() && is_outside(&event) {
                    close.run(());
                }
            }
        >
            <div class=classes([cs::modal::FOCUS_LOCK, cs::modal::POSITION_CENTER])>
                <div class=classes([cs::modal::DIALOG, width, refresh, "sheet"])>
                    <div class=cs::modal::CONTAINER>
                        <div class=cs::modal::HEADER>
                            <div class=classes([
                                cs::header::ROOT,
                                cs::header::ROOT_VARIANT_H2,
                                cs::header::REFRESH,
                            ])>
                                <div class=head>
                                    <div class=classes([
                                        cs::header::TITLE,
                                        cs::header::TITLE_VARIANT_H2,
                                        cs::header::REFRESH,
                                    ])>
                                        <h2 class=classes([
                                            cs::header::HEADING,
                                            cs::header::HEADING_VARIANT_H2,
                                        ])>
                                            <span class=cs::header::HEADING_TEXT_VARIANT_H2>{title}</span>
                                        </h2>
                                    </div>
                                    <div class=classes([
                                        cs::header::ACTIONS,
                                        cs::header::ACTIONS_VARIANT_H2,
                                        cs::header::REFRESH,
                                    ])>
                                        <Close press=close />
                                    </div>
                                </div>
                            </div>
                        </div>
                        <div class=cs::modal::CONTENT>
                            <div class="stack">
                                {move || {
                                    open.get().then(|| children.with_value(|children| children()))
                                }}
                            </div>
                        </div>
                    </div>
                </div>
            </div>
        </dialog>
    }
}

/// What a dialog ends with: the buttons that finish it.
#[component]
pub fn Foot(children: Children) -> impl IntoView {
    view! {
        <div class=classes([cs::modal::FOOTER, "foot"])>
            <div class="row end">{children()}</div>
        </div>
    }
}

/// Asks before something that cannot be taken back.
#[component]
pub fn Confirm(
    #[prop(into)] title: Signal<String>,
    open: RwSignal<bool>,
    /// What the button says that goes on.
    #[prop(into)]
    action: Signal<String>,
    #[prop(into)] act: Callback<()>,
    #[prop(optional, into)] off: Signal<bool>,
    #[prop(optional, into)] busy: Signal<bool>,
    children: ChildrenFn,
) -> impl IntoView {
    let t = use_t();
    let children = StoredValue::new(children);
    let close = move |()| open.set(false);
    view! {
        <Dialog title=title open=open close=close>
            {children.with_value(|children| children())}
            <Foot>
                <Button kind=Kind::Plain press=close>
                    {t.at("parts.cancel")}
                </Button>
                <Button kind=Kind::Primary off=off busy=busy press=act>
                    {action}
                </Button>
            </Foot>
        </Dialog>
    }
}

/// Copies a text to the clipboard.
#[component]
pub fn Copy(
    #[prop(into)] text: Signal<String>,
    #[prop(optional, into)] label: Option<Signal<String>>,
    #[prop(optional)] kind: Kind,
) -> impl IntoView {
    let t = use_t();
    let copied = RwSignal::new(None);
    let copy = move |()| {
        let text = text.get_untracked();
        leptos::task::spawn_local(async move {
            copied.set(Some(browser::copy(&text).await));
            browser::sleep(3000).await;
            // The part may be gone by then.
            let _ = copied.try_set(None);
        });
    };
    let said = move || {
        let (good, says) = match copied.get()? {
            true => (Tone::Good, "parts.copied"),
            false => (Tone::Bad, "parts.copy_failed"),
        };
        Some(view! { <Status tone=good>{t.text(says)}</Status> })
    };
    let label = label.unwrap_or_else(|| t.at("parts.copy"));
    let button = match kind {
        Kind::Icon => {
            view! { <Button kind=kind icon=svg::COPY label=label press=copy /> }.into_any()
        }
        _ => view! {
            <Button kind=kind icon=svg::COPY press=copy>
                {label}
            </Button>
        }
        .into_any(),
    };
    view! {
        <span class="copy">
            {button} <span role="status">{said}</span>
        </span>
    }
}

/// A command or an address with a button that copies it.
#[component]
pub fn Snippet(#[prop(into)] text: String) -> impl IntoView {
    view! {
        <div class="snippet">
            <Copy text=text.clone() kind=Kind::Icon />
            <code>{text}</code>
        </div>
    }
}

/// A link that leaves this page open.
#[component]
pub fn External(
    #[prop(into)] to: String,
    /// It looks like a button.
    #[prop(optional)]
    button: Option<Kind>,
    children: Children,
) -> impl IntoView {
    let t = use_t();
    let (class, inside) = match button {
        Some(kind) => {
            let icon = classes([cs::button::ICON, cs::button::ICON_RIGHT]);
            let inside = view! {
                <span>{children()}</span>
                <Icon of=svg::EXTERNAL class=icon />
            };
            (kind.of_link(), inside.into_any())
        }
        None => {
            let inside = view! {
                <span>{children()}</span>
                <span class=cs::link::ICON_WRAPPER>
                    " " <span class=cs::link::ICON>
                        <Icon of=svg::EXTERNAL />
                    </span>
                </span>
            };
            (link(), inside.into_any())
        }
    };
    view! {
        <a href=to class=class target="_blank" rel="noopener noreferrer">
            {inside}
            <span class="heard">{t.at("parts.external")}</span>
        </a>
    }
}

/// The looks of a link.
pub fn link() -> String {
    classes([
        cs::link::LINK,
        cs::link::VARIANT_PRIMARY,
        cs::link::FONT_SIZE_BODY_M,
    ])
}

/// The looks of a link that is the heading of a card.
pub fn heading_link() -> String {
    classes([
        cs::link::LINK,
        cs::link::VARIANT_PRIMARY,
        cs::link::FONT_SIZE_HEADING_M,
    ])
}

/// How much of it is done, from 0 to 100.
#[component]
pub fn Progress(
    #[prop(into)] label: Signal<String>,
    #[prop(into)] percent: Signal<f64>,
) -> impl IntoView {
    let bar = move || {
        let complete = if percent.get() >= 100.0 {
            cs::progress_bar::COMPLETE
        } else {
            ""
        };
        classes([cs::progress_bar::PROGRESS, complete])
    };
    view! {
        <label class=cs::progress_bar::ROOT>
            <span class=cs::progress_bar::WORD_WRAP>{label}</span>
            <span class=cs::progress_bar::PROGRESS_CONTAINER>
                <progress class=bar max="100" value=move || percent.get().to_string()></progress>
                <span class=cs::progress_bar::PERCENTAGE_CONTAINER aria-hidden="true">
                    <small>
                        {move || format!("{:.0}%", percent.get())}
                    </small>
                </span>
            </span>
        </label>
    }
}

/// The pages to offer around `here` of `count`. Nothing stands for what is left out.
fn offered(here: usize, count: usize) -> Vec<Option<usize>> {
    let near = |page: &usize| *page == 1 || *page == count || page.abs_diff(here) <= 2;
    let mut offered: Vec<Option<usize>> = Vec::new();
    for page in (1..=count).filter(near) {
        if let Some(Some(last)) = offered.last()
            && last + 1 < page
        {
            offered.push(None);
        }
        offered.push(Some(page));
    }
    offered
}

/// Goes through what does not fit on one page. Pages count from 1.
#[component]
pub fn Pages(page: RwSignal<usize>, #[prop(into)] count: Signal<usize>) -> impl IntoView {
    let t = use_t();
    let here = Memo::new(move |_| page.get().clamp(1, count.get().max(1)));
    let arrow = move |icon, name: &'static str, to: Signal<Option<usize>>| {
        let class = move || {
            let off = match to.get() {
                Some(_) => "",
                None => cs::pagination::BUTTON_DISABLED,
            };
            classes([cs::pagination::ARROW, cs::pagination::BUTTON, off])
        };
        view! {
            <li class=cs::pagination::PAGE_ITEM>
                <button
                    type="button"
                    class=class
                    aria-label=t.at(name)
                    disabled=move || to.get().is_none()
                    on:click=move |_| {
                        if let Some(to) = to.get_untracked() {
                            page.set(to);
                        }
                    }
                >
                    <Icon of=icon />
                </button>
            </li>
        }
    };
    let before = Signal::derive(move || (here.get() > 1).then(|| here.get() - 1));
    let after = Signal::derive(move || (here.get() < count.get()).then(|| here.get() + 1));
    let number = move |offered: Option<usize>| {
        let Some(number) = offered else {
            return view! { <li class=cs::pagination::DOTS>"…"</li> }.into_any();
        };
        let is_here = here.get() == number;
        let current = if is_here {
            cs::pagination::BUTTON_CURRENT
        } else {
            ""
        };
        let class = classes([cs::pagination::PAGE_NUMBER, cs::pagination::BUTTON, current]);
        view! {
            <li class=cs::pagination::PAGE_ITEM>
                <button
                    type="button"
                    class=class
                    aria-current=is_here.then_some("page")
                    on:click=move |_| page.set(number)
                >
                    {number}
                </button>
            </li>
        }
        .into_any()
    };
    view! {
        <ul class=cs::pagination::ROOT class:hidden=move || count.get() < 2>
            {arrow(svg::ANGLE_LEFT, "parts.previous_page", before)}
            {move || offered(here.get(), count.get()).into_iter().map(number).collect_view()}
            {arrow(svg::ANGLE_RIGHT, "parts.next_page", after)}
        </ul>
    }
}

/// Who wrote a problem.
#[component]
pub fn Authors(
    /// A name, and the address of a page about the person.
    people: Vec<(String, Option<String>)>,
) -> impl IntoView {
    let t = use_t();
    let person = |(index, (name, page)): (usize, (String, Option<String>))| {
        let name = match page {
            Some(page) => view! {
                <a href=page target="_blank" rel="noopener noreferrer">{name}</a>
            }
            .into_any(),
            None => name.into_any(),
        };
        view! { {(index > 0).then_some(", ")} {name} }
    };
    (!people.is_empty()).then(|| {
        view! {
            <p>
                {t.text("parts.authors")} ": "
                {people.into_iter().enumerate().map(person).collect_view()}
            </p>
        }
    })
}

/// Parts of a screen of which one is shown. `chosen` is the name of that part.
#[component]
pub fn Tabs(
    #[prop(into)] label: Signal<String>,
    #[prop(into)] tabs: Signal<Vec<(&'static str, String)>>,
    #[prop(into)] chosen: Signal<&'static str>,
    #[prop(into)] choose: Callback<&'static str>,
    #[prop(into)] shown: ViewFn,
) -> impl IntoView {
    let t = use_t();
    let row = NodeRef::<html::Ul>::new();
    let active = |here: Memo<bool>| match here.get() {
        true => cs::tabs::TABS_TAB_ACTIVE,
        false => "",
    };
    let tab = move |(name, text): (&'static str, String)| {
        let here = Memo::new(move |_| chosen.get() == name);
        let around = move || {
            classes([
                cs::tabs::TABS_TAB_HEADER_CONTAINER,
                cs::tabs::REFRESH,
                active(here),
            ])
        };
        let class = move || classes([cs::tabs::TABS_TAB_LINK, cs::tabs::REFRESH, active(here)]);
        view! {
            <li class=cs::tabs::TABS_TAB role="presentation">
                <div class=around>
                    <button
                        type="button"
                        role="tab"
                        class=class
                        id=format!("tab-{name}")
                        aria-selected=move || if here.get() { "true" } else { "false" }
                        aria-controls="tab-shown"
                        tabindex=move || if here.get() { 0 } else { -1 }
                        on:click=move |_| choose.run(name)
                    >
                        <span class=cs::tabs::TABS_TAB_LABEL>
                            <span>{text}</span>
                        </span>
                    </button>
                </div>
            </li>
        }
    };
    // On a narrow screen, not all of them fit. What is hidden to the left and to the right.
    let more = RwSignal::new((false, false));
    let look = move || {
        if let Some(row) = row.get_untracked() {
            let (at, room, all) = (row.scroll_left(), row.client_width(), row.scroll_width());
            more.set((at > 1, at + room + 1 < all));
        }
    };
    let scroll = move |side: f64| {
        if let Some(row) = row.get_untracked() {
            browser::scroll_by(&row, side * f64::from(row.client_width()) * 0.75);
        }
    };
    Effect::new(move || {
        tabs.track();
        let selector = format!("#tab-{}", chosen.get());
        if let Some(row) = row.get() {
            browser::reveal(&row, &selector);
            look();
        }
    });
    browser::on_move(look);
    let arrow = move |left: bool| {
        let (side, scrollable, icon, name, way) = if left {
            (
                cs::tabs::PAGINATION_BUTTON_LEFT,
                cs::tabs::PAGINATION_BUTTON_LEFT_SCROLLABLE,
                svg::ANGLE_LEFT,
                "parts.scroll_left",
                -1.0,
            )
        } else {
            (
                cs::tabs::PAGINATION_BUTTON_RIGHT,
                cs::tabs::PAGINATION_BUTTON_RIGHT_SCROLLABLE,
                svg::ANGLE_RIGHT,
                "parts.scroll_right",
                1.0,
            )
        };
        let can = move || {
            let (to_left, to_right) = more.get();
            if left { to_left } else { to_right }
        };
        let class = move || {
            let scrollable = if can() { scrollable } else { "" };
            classes([cs::tabs::PAGINATION_BUTTON, side, scrollable])
        };
        let needed = move || {
            let (left, right) = more.get();
            left || right
        };
        move || {
            needed().then(|| {
                view! {
                    <span class=class>
                        <Button
                            kind=Kind::Icon
                            icon=icon
                            label=t.at(name)
                            off=Signal::derive(move || !can())
                            press=move |()| scroll(way)
                        />
                    </span>
                }
            })
        }
    };
    // The arrows go through the tabs, and the tabulator goes on to what is shown.
    let step = move |event: leptos::ev::KeyboardEvent| {
        let tabs = tabs.get_untracked();
        let here = chosen.get_untracked();
        let here = tabs.iter().position(|(name, _)| *name == here);
        let (here, last) = (here.unwrap_or_default(), tabs.len().max(1) - 1);
        let to = match &*event.key() {
            "ArrowRight" if here == last => 0,
            "ArrowRight" => here + 1,
            "ArrowLeft" if here == 0 => last,
            "ArrowLeft" => here - 1,
            "Home" => 0,
            "End" => last,
            _ => return,
        };
        event.prevent_default();
        choose.run(tabs[to].0);
        if let Some(row) = row.get_untracked() {
            browser::focus(&row, &format!("#tab-{}", tabs[to].0));
        }
    };
    let head = classes([cs::tabs::TABS_HEADER, cs::tabs::TABS_HEADER_WITH_DIVIDER]);
    view! {
        <div class=cs::tabs::TABS>
            <div class=head>
                <div class=cs::tabs::TAB_HEADER_SCROLL_CONTAINER>
                    {arrow(true)}
                    <ul
                        class=cs::tabs::TABS_HEADER_LIST
                        role="tablist"
                        aria-label=label
                        node_ref=row
                        on:keydown=step
                        on:scroll=move |_| look()
                    >
                        {move || tabs.get().into_iter().map(tab).collect_view()}
                    </ul>
                    {arrow(false)}
                </div>
            </div>
            <div class=classes([cs::tabs::TABS_CONTENT_WRAPPER, cs::tabs::WITH_PADDINGS])>
                <div
                    class=classes([cs::tabs::TABS_CONTENT, cs::tabs::TABS_CONTENT_ACTIVE])
                    role="tabpanel"
                    id="tab-shown"
                    aria-labelledby=move || format!("tab-{}", chosen.get())
                >
                    <div class="stack">{move || shown.run()}</div>
                </div>
            </div>
        </div>
    }
}

/// Rows with the same columns.
#[component]
pub fn Table(
    heads: Vec<String>,
    #[prop(into)] rows: ViewFn,
    /// What the table is about, where no heading says so.
    #[prop(optional, into)]
    label: Option<String>,
    /// What stands there when there are no rows.
    #[prop(optional_no_strip)]
    none: Option<AnyView>,
    /// It goes up to the edges of its frame.
    #[prop(optional)]
    bare: bool,
) -> impl IntoView {
    let (around, of_head) = if bare {
        (cs::table::VARIANT_CONTAINER, "")
    } else {
        ("", cs::table::header_cell::HEADER_CELL_VARIANT_EMBEDDED)
    };
    let head = classes([
        cs::table::header_cell::HEADER_CELL,
        of_head,
        cs::table_header_cell::HEADER_CELL,
        cs::table::header_cell::IS_VISUAL_REFRESH,
        cs::table::header_cell::WITH_PADDINGS,
        cs::table_header_cell::NO_DIVIDER,
    ]);
    let last = heads.len().saturating_sub(1);
    let none = none.map(|none| {
        view! {
            <tr>
                <td class=cs::table::CELL_MERGED colspan=heads.len()>
                    <div class=cs::table::CELL_MERGED_CONTENT>{none}</div>
                </td>
            </tr>
        }
    });
    let head = move |(at, name)| {
        view! {
            <th class=head.clone() scope="col" data-rightmost=(at == last).then_some("true")>
                <div class=cs::table::header_cell::HEADER_CELL_MAIN>
                    <div class=cs::table::header_cell::HEADER_CELL_CONTENT>
                        <div class=cs::table::header_cell::HEADER_CELL_TEXT>{name}</div>
                    </div>
                </div>
                <span class=cs::table::resizer::DIVIDER></span>
            </th>
        }
    };
    view! {
        <div class=classes([cs::table::WRAPPER, around])>
            <table class=cs::table::TABLE aria-label=label>
                <thead>
                    <tr>{heads.into_iter().enumerate().map(head).collect_view()}</tr>
                </thead>
                <tbody>{none} {move || rows.run()}</tbody>
            </table>
        </div>
    }
}

/// One row of a table.
#[component]
pub fn Row(children: Children) -> impl IntoView {
    view! { <tr>{children()}</tr> }
}

/// One value in a row of a table.
#[component]
pub fn Cell(
    /// A long text goes on in the next line.
    #[prop(optional)]
    wrap: bool,
    #[prop(optional, into)] class: String,
    children: Children,
) -> impl IntoView {
    let wrap = if wrap {
        cs::table::body_cell::BODY_CELL_WRAP
    } else {
        ""
    };
    let cell = classes([
        cs::table::body_cell::BODY_CELL,
        cs::table_body_cell::CELL,
        cs::table::body_cell::IS_VISUAL_REFRESH,
        wrap,
        &class,
    ]);
    let content = classes([
        cs::table::body_cell::BODY_CELL_CONTENT,
        cs::table::body_cell::WITH_PADDINGS,
    ]);
    view! {
        <td class=cell>
            <div class=content>{children()}</div>
        </td>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_pages_around_this_one() {
        let shown = |here, count| {
            let page = |page: Option<usize>| page.map_or("…".into(), |page| page.to_string());
            let pages = offered(here, count).into_iter().map(page);
            pages.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(shown(1, 1), "1");
        assert_eq!(shown(1, 9), "1 2 3 … 9");
        assert_eq!(shown(5, 9), "1 … 3 4 5 6 7 … 9");
        assert_eq!(shown(9, 9), "1 … 7 8 9");
    }

    #[test]
    fn joins_the_names_that_there_are() {
        assert_eq!(classes(["a", "", "b"]), "a b");
        assert_eq!(classes([""]), "");
    }
}

/// Catalog data shared by organizers and participants.
pub struct Challenge {
    pub name: String,
    pub to: String,
    pub summary: String,
    pub badges: Vec<(Tone, String)>,
    pub authors: Vec<(String, Option<String>)>,
    pub tags: Vec<String>,
}

#[component]
pub fn ChallengeCard(
    challenge: Challenge,
    /// When choosing problems, the title is a control instead of a page link.
    #[prop(optional)]
    picker: Option<AnyView>,
    #[prop(optional)] selected: Option<RwSignal<Vec<String>>>,
    #[prop(optional)] layout: &'static str,
    #[prop(optional, into)] chosen: Signal<bool>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    use crate::router::Link;
    let t = use_t();
    let theme = move |theme: String| {
        let Some(selected) = selected else {
            return view! {<Badge tone=Tone::Quiet>{theme}</Badge>}.into_any();
        };
        let (name, mine) = (theme.clone(), theme.clone());
        let on = Memo::new(move |_| selected.with(|themes| themes.contains(&mine)));
        let says = [("tag", name.clone())];
        let label = move || {
            let key = if on.get() {
                "card.tag_active_aria"
            } else {
                "card.tag_inactive_aria"
            };
            t.fill(key, says.clone())
        };
        let change = move |_| {
            selected.update(|themes| {
                let before = themes.len();
                themes.retain(|other| *other != theme);
                if themes.len() == before {
                    themes.push(theme.clone());
                }
            });
        };
        view! {
            <button
                type="button"
                class="chip"
                aria-pressed=move || if on.get() { "true" } else { "false" }
                aria-label=label
                on:click=change
            >
                {name}
            </button>
        }
        .into_any()
    };
    let badges = challenge
        .badges
        .into_iter()
        .map(|(tone, text)| view! {<Badge tone=tone>{text}</Badge>})
        .collect_view();
    let tags = (!challenge.tags.is_empty()).then(|| {
        view! {
            <div class="catalog-tags">
                <div class="strong">{t.at("card.tags_header")}</div>
                <div class="row">{challenge.tags.into_iter().map(theme).collect_view()}</div>
            </div>
        }
    });
    let heading = picker.unwrap_or_else(|| {
        view! {
            <Link to=challenge.to class=heading_link()>{challenge.name}</Link>
        }
        .into_any()
    });
    view! {
        <article class=classes(["card",layout]) class:chosen=move ||chosen.get()>
            <div class="stack xs">
                <h3>{heading}</h3>
                <div class="row">{badges}</div>
            </div>
            <div>
                <p>{challenge.summary}</p>
                <Authors people=challenge.authors />
            </div>
            {tags}
            {children.map(|render|render())}
        </article>
    }
}

//! What screens are made of. Every part is an element of HTML that a browser already knows how
//! to operate by keyboard and to announce, with a class for its looks.

use leptos::html;
use leptos::prelude::*;

use crate::browser;
use crate::i18n::use_t;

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

impl Tone {
    pub fn class(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Good => "good",
            Self::Warning => "warning",
            Self::Bad => "bad",
            Self::Quiet => "quiet",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Info => "i",
            Self::Good => "✓",
            Self::Warning | Self::Bad => "!",
            Self::Quiet => "–",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    Primary,
    /// Looks like a link.
    Plain,
}

#[component]
pub fn Button(
    #[prop(optional)] kind: Kind,
    /// Nobody can press it at the moment.
    #[prop(optional, into)]
    off: Signal<bool>,
    /// What it started is still going on.
    #[prop(optional, into)]
    busy: Signal<bool>,
    /// What it does, when its text does not say so.
    #[prop(optional, into)]
    label: Option<String>,
    /// Submits the form around it.
    #[prop(optional)]
    submits: bool,
    #[prop(optional, into)] press: Option<Callback<()>>,
    children: Children,
) -> impl IntoView {
    let class = match kind {
        Kind::Normal => "button",
        Kind::Primary => "button primary",
        Kind::Plain => "button plain",
    };
    view! {
        <button
            type=if submits { "submit" } else { "button" }
            class=class
            aria-label=label
            disabled=move || off.get() || busy.get()
            aria-busy=move || busy.get().then_some("true")
            on:click=move |_| {
                if let Some(press) = press {
                    press.run(());
                }
            }
        >
            {move || busy.get().then(|| view! { <span class="spinner" aria-hidden="true"></span> })}
            {children()}
        </button>
    }
}

/// A message that belongs to a part of the screen.
#[component]
pub fn Notice(
    #[prop(optional)] tone: Tone,
    #[prop(optional, into)] title: Option<Signal<String>>,
    #[prop(optional, into)] close: Option<Callback<()>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let t = use_t();
    // Bad news interrupts whoever listens to the page; the rest waits.
    let role = if tone == Tone::Bad { "alert" } else { "status" };
    view! {
        <div class=format!("notice {}", tone.class()) role=role>
            <span class="mark" aria-hidden="true">{tone.mark()}</span>
            <div class="stack tight">
                {title.map(|title| view! { <strong>{title}</strong> })}
                {children.map(|children| children())}
            </div>
            {close.map(|close| {
                view! {
                    <button
                        type="button"
                        class="close"
                        aria-label=t.at("parts.close")
                        on:click=move |_| close.run(())
                    >
                        "×"
                    </button>
                }
            })}
        </div>
    }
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
    view! {
        <Notice tone=Tone::Bad title=title>
            {(!hint.is_empty()).then(|| view! { <p>{hint}</p> })}
            {(!causes.is_empty())
                .then(|| {
                    view! {
                        <div>
                            <strong>{t.text("parts.causes")}</strong>
                            <ul>
                                {causes
                                    .into_iter()
                                    .map(|cause| view! { <li>{cause}</li> })
                                    .collect_view()}
                            </ul>
                        </div>
                    }
                })}
            {retry
                .map(|(label, retry)| {
                    view! {
                        <div>
                            <Button press=retry>{label}</Button>
                        </div>
                    }
                })}
        </Notice>
    }
}

/// The title of a screen.
#[component]
pub fn Title(
    #[prop(into)] text: Signal<String>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    /// Buttons beside the title.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    view! {
        <header class="title">
            <div>
                <h1>{text}</h1>
                {about.map(|about| view! { <p class="faint">{about}</p> })}
            </div>
            {children.map(|children| view! { <div class="row">{children()}</div> })}
        </header>
    }
}

/// A framed part of a screen with a heading.
#[component]
pub fn Panel(
    #[prop(optional, into)] title: Option<Signal<String>>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    #[prop(optional, into)] actions: ViewFn,
    children: Children,
) -> impl IntoView {
    view! {
        <section class="panel-box">
            {title
                .map(|title| {
                    view! {
                        <header>
                            <div>
                                <h2>{title}</h2>
                                {about.map(|about| view! { <p class="faint">{about}</p> })}
                            </div>
                            <div class="row">{move || actions.run()}</div>
                        </header>
                    }
                })}
            <div class="stack">{children()}</div>
        </section>
    }
}

/// What a visitor can open when it is needed.
#[component]
pub fn More(
    #[prop(into)] title: Signal<String>,
    #[prop(optional)] open: bool,
    children: Children,
) -> impl IntoView {
    view! {
        <details class="more" prop:open=open open=open>
            <summary>{title}</summary>
            <div class="stack">{children()}</div>
        </details>
    }
}

#[component]
pub fn Badge(#[prop(optional)] tone: Tone, children: Children) -> impl IntoView {
    view! { <span class=format!("badge {}", tone.class())>{children()}</span> }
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
    view! {
        <span class=format!("status {}", tone.class())>
            {if moving {
                view! { <span class="spinner" aria-hidden="true"></span> }.into_any()
            } else {
                view! { <span class="mark" aria-hidden="true">{tone.mark()}</span> }.into_any()
            }}
            {children()}
        </span>
    }
}

#[component]
pub fn Loading(#[prop(optional, into)] text: Option<Signal<String>>) -> impl IntoView {
    let text = text.unwrap_or_else(|| use_t().at("parts.loading"));
    view! {
        <p class="center faint" role="status">
            <span class="spinner" aria-hidden="true"></span>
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
            <strong>{title}</strong>
            {(!about.is_empty()).then(|| view! { <p class="faint">{about}</p> })}
            {children.map(|children| children())}
        </div>
    }
}

/// Names and values side by side.
#[component]
pub fn Pairs(items: Vec<(String, AnyView)>) -> impl IntoView {
    let item = |(name, value)| {
        view! {
            <div>
                <dt>{name}</dt>
                <dd>{value}</dd>
            </div>
        }
    };
    view! { <dl class="pairs">{items.into_iter().map(item).collect_view()}</dl> }
}

/// Something to fill in, with its name, what it is for and what is wrong with it.
#[component]
pub fn Field(
    #[prop(into)] label: Signal<String>,
    #[prop(optional, into)] about: Option<Signal<String>>,
    #[prop(optional, into)] note: Option<Signal<String>>,
    #[prop(optional, into)] wrong: Signal<Option<String>>,
    children: Children,
) -> impl IntoView {
    view! {
        <label class="form-field">
            <span class="name">{label}</span>
            {about.map(|about| view! { <span class="faint">{about}</span> })}
            {children()}
            {move || wrong.get().map(|wrong| view! { <span class="wrong" role="alert">{wrong}</span> })}
            {note.map(|note| view! { <span class="faint small">{note}</span> })}
        </label>
    }
}

/// On or off.
#[component]
pub fn Toggle(
    #[prop(into)] on: Signal<bool>,
    #[prop(into)] change: Callback<bool>,
    #[prop(optional, into)] off_limits: Signal<bool>,
    children: Children,
) -> impl IntoView {
    view! {
        <label class="toggle">
            <input
                type="checkbox"
                role="switch"
                prop:checked=on
                disabled=off_limits
                on:change=move |event| change.run(event_target_checked(&event))
            />
            <span>{children()}</span>
        </label>
    }
}

/// One of a few.
#[component]
pub fn Segments<V: Clone + PartialEq + Send + Sync + 'static>(
    #[prop(into)] label: Signal<String>,
    /// What can be chosen, with its text.
    choices: Vec<(V, String)>,
    #[prop(into)] chosen: Signal<V>,
    #[prop(into)] choose: Callback<V>,
) -> impl IntoView {
    let choice = move |(value, text): (V, String)| {
        let mine = value.clone();
        let is_chosen = Memo::new(move |_| chosen.get() == mine);
        view! {
            <button
                type="button"
                aria-pressed=move || if is_chosen.get() { "true" } else { "false" }
                on:click=move |_| choose.run(value.clone())
            >
                {text}
            </button>
        }
    };
    view! {
        <div class="segments" role="group" aria-label=label>
            {choices.into_iter().map(choice).collect_view()}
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
    let t = use_t();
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
    view! {
        <dialog
            node_ref=element
            class=if wide { "dialog wide" } else { "dialog" }
            aria-label=title
            on:cancel=move |event: leptos::ev::Event| {
                event.prevent_default();
                close.run(());
            }
        >
            <header>
                <h2>{title}</h2>
                <button
                    type="button"
                    class="close"
                    aria-label=t.at("parts.close")
                    on:click=move |_| close.run(())
                >
                    "×"
                </button>
            </header>
            <div class="stack">
                {move || open.get().then(|| children.with_value(|children| children()))}
            </div>
        </dialog>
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
    let said = move || match copied.get() {
        Some(true) => t.text("parts.copied"),
        Some(false) => t.text("parts.copy_failed"),
        None => String::new(),
    };
    view! {
        <span class="copy">
            <Button kind=kind press=copy>
                {label.unwrap_or_else(|| t.at("parts.copy"))}
            </Button>
            <span class="faint small" role="status">{said}</span>
        </span>
    }
}

/// A command or an address with a button that copies it.
#[component]
pub fn Snippet(#[prop(into)] text: String) -> impl IntoView {
    view! {
        <div class="snippet">
            <pre><code>{text.clone()}</code></pre>
            <Copy text=text />
        </div>
    }
}

/// A link that leaves this page open.
#[component]
pub fn External(
    #[prop(into)] to: String,
    #[prop(optional, into)] class: String,
    children: Children,
) -> impl IntoView {
    let t = use_t();
    view! {
        <a href=to class=class target="_blank" rel="noopener noreferrer">
            {children()}
            <span class="outside" role="img" aria-label=t.at("parts.external")>"↗"</span>
        </a>
    }
}

/// How much of it is done, from 0 to 100.
#[component]
pub fn Progress(
    #[prop(into)] label: Signal<String>,
    #[prop(into)] percent: Signal<f64>,
) -> impl IntoView {
    view! {
        <label class="progress">
            <span class="small faint">{label}</span>
            <progress max="100" value=move || percent.get().to_string()></progress>
        </label>
    }
}

/// Goes through what does not fit on one page. Pages count from 1.
#[component]
pub fn Pages(page: RwSignal<usize>, #[prop(into)] count: Signal<usize>) -> impl IntoView {
    let t = use_t();
    let here = Memo::new(move |_| page.get().clamp(1, count.get().max(1)));
    view! {
        <nav class="row pages" class:hidden=move || count.get() < 2>
            <Button
                off=Signal::derive(move || here.get() <= 1)
                label=t.text("parts.previous_page")
                press=move |()| page.set(here.get_untracked() - 1)
            >
                "‹"
            </Button>
            <span>{move || format!("{} / {}", here.get(), count.get().max(1))}</span>
            <Button
                off=Signal::derive(move || here.get() >= count.get())
                label=t.text("parts.next_page")
                press=move |()| page.set(here.get_untracked() + 1)
            >
                "›"
            </Button>
        </nav>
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
            <p class="faint authors">
                {t.text("parts.authors")}
                ": "
                {people.into_iter().enumerate().map(person).collect_view()}
            </p>
        }
    })
}

//! What opens below the button that it belongs to.

use leptos::html;
use leptos::prelude::*;

use super::classes;
use crate::browser;
use crate::cloudscape as cs;

/// Where there is room for it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    left: f64,
    /// From the top of the window, or from its bottom when it opens upwards.
    from: f64,
    up: bool,
    /// How wide the button is, and how high the list can be.
    width: f64,
    height: f64,
}

/// The place for a list at a button, which has a left edge, a top, a bottom and a width.
fn place([left, top, bottom, width]: [f64; 4], window: f64) -> Place {
    const EDGE: f64 = 16.0;
    let (above, below) = (top - EDGE, window - bottom - EDGE);
    let up = below < 200.0 && above > below;
    Place {
        left,
        from: if up { window - top } else { bottom },
        up,
        width,
        height: if up { above } else { below }.clamp(100.0, 400.0),
    }
}

/// A list that a button opens. The button keeps the focus.
#[derive(Clone, Copy)]
pub(super) struct Popup {
    pub open: RwSignal<bool>,
    pub button: NodeRef<html::Button>,
    /// What the arrows went to.
    pub here: RwSignal<Option<usize>>,
    /// It was the keyboard that went there.
    pub by_key: RwSignal<bool>,
    list: NodeRef<html::Div>,
    place: RwSignal<Place>,
}

/// Which one a key goes to.
fn step(key: &str, here: Option<usize>, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (key, here) {
        ("Home", _) | ("ArrowDown", None) => 0,
        ("End", _) | ("ArrowUp", None) => last,
        ("ArrowDown", Some(here)) => last.min(here + 1),
        ("ArrowUp", Some(here)) => here.saturating_sub(1),
        _ => return None,
    })
}

impl Popup {
    pub fn new() -> Self {
        let popup = Self {
            open: RwSignal::new(false),
            button: NodeRef::new(),
            here: RwSignal::new(None),
            by_key: RwSignal::new(false),
            list: NodeRef::new(),
            place: RwSignal::new(Place::default()),
        };
        Effect::new(move || {
            if popup.open.get() {
                browser::on_move(move || popup.settle());
            }
        });
        popup
    }

    /// Finds the place anew. The button may be somewhere else by now.
    fn settle(self) {
        let button = self.button.try_get_untracked().flatten();
        let height = browser::window().and_then(|window| window.inner_height().ok()?.as_f64());
        if let (Some(button), Some(height)) = (button, height) {
            let edges = button.get_bounding_client_rect();
            let edges = [edges.left(), edges.top(), edges.bottom(), edges.width()];
            let _ = self.place.try_set(place(edges, height));
        }
    }

    pub fn show(self, here: Option<usize>) {
        self.settle();
        self.here.set(here);
        self.open.set(true);
    }

    pub fn close(self) {
        // The focus also leaves when another screen takes the place of this one.
        let _ = self.open.try_set(false);
    }

    /// What a key does to the list: goes through it, closes it, or takes `here`.
    pub fn key(
        self,
        event: &leptos::ev::KeyboardEvent,
        texts: &[String],
        chosen: Option<usize>,
        take: impl FnOnce(usize),
    ) {
        let key = event.key();
        let (open, here) = (self.open.get_untracked(), self.here.get_untracked());
        let opens = matches!(&*key, "ArrowDown" | "ArrowUp" | "Enter" | " ");
        self.by_key.set(true);
        match (&*key, open) {
            (_, false) if opens => self.show(chosen.or((!texts.is_empty()).then_some(0))),
            ("Escape", true) => {
                // A dialog around it stays open.
                event.stop_propagation();
                self.close();
            }
            ("Tab", true) => return self.close(),
            ("Enter" | " ", true) => {
                if let Some(here) = here {
                    take(here);
                }
            }
            (key, true) => {
                let to = step(key, here, texts.len()).or_else(|| starting(key, texts, here));
                let Some(to) = to else { return };
                self.here.set(Some(to));
                if let Some(list) = self.list.get_untracked() {
                    browser::reveal(&list, &format!("[data-place='{to}']"));
                }
            }
            _ => return,
        }
        event.prevent_default();
    }

    /// The list, as long as it is open.
    pub fn view(self, inside: impl Fn() -> AnyView + Copy + Send + 'static) -> impl IntoView {
        let class = move || {
            let up = self.place.with(|place| place.up);
            classes([
                cs::dropdown::DROPDOWN,
                cs::dropdown::OPEN,
                cs::dropdown::WITH_LIMITED_WIDTH,
                cs::dropdown::HIDE_BLOCK_BORDER,
                cs::dropdown::REFRESH,
                if up {
                    cs::dropdown::DROPDOWN_DROP_UP
                } else {
                    ""
                },
            ])
        };
        let style = move || {
            let Place {
                left,
                from,
                up,
                width,
                ..
            } = self.place.get();
            let side = if up { "end" } else { "start" };
            format!(
                "position: fixed; inset-inline-start: {left}px; inset-block-{side}: {from}px; \
                 inline-size: max-content; min-inline-size: {width}px; \
                 max-inline-size: max({width}px, min(465px, 100vw - {left}px - 16px))"
            )
        };
        let height = move || {
            let height = self.place.with(|place| place.height);
            format!("max-block-size: {height}px")
        };
        let wrapper = classes([
            cs::dropdown::DROPDOWN_CONTENT_WRAPPER,
            cs::dropdown::REFRESH,
        ]);
        let view = move || {
            view! {
                <div
                    class=class
                    style=style
                    data-open="true"
                    data-animating="true"
                    // The button keeps the focus.
                    on:mousedown=|event| event.prevent_default()
                    node_ref=self.list
                >
                    <div class=wrapper.clone()>
                        <div class=cs::dropdown::DROPDOWN_CONTENT style=height>
                            {inside()}
                        </div>
                    </div>
                </div>
            }
        };
        move || self.open.get().then(view.clone())
    }
}

/// The next text that starts with a letter.
fn starting(letter: &str, texts: &[String], here: Option<usize>) -> Option<usize> {
    let letter = letter.to_lowercase();
    if letter.chars().count() != 1 {
        return None;
    }
    let after = here.map_or(0, |here| here + 1);
    let places = (after..texts.len()).chain(0..after.min(texts.len()));
    let mut places = places.filter(|place| texts[*place].to_lowercase().starts_with(&letter));
    places.next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_where_there_is_room() {
        let below = place([10.0, 100.0, 132.0, 200.0], 800.0);
        assert_eq!((below.up, below.from, below.height), (false, 132.0, 400.0));
        let above = place([10.0, 700.0, 732.0, 200.0], 800.0);
        assert_eq!((above.up, above.from, above.height), (true, 100.0, 400.0));
        let nowhere = place([10.0, 60.0, 92.0, 200.0], 180.0);
        assert_eq!((nowhere.up, nowhere.height), (false, 100.0));
    }

    #[test]
    fn goes_through_a_list_with_keys() {
        assert_eq!(step("ArrowDown", None, 3), Some(0));
        assert_eq!(step("ArrowDown", Some(2), 3), Some(2));
        assert_eq!(step("ArrowUp", Some(0), 3), Some(0));
        assert_eq!(step("End", Some(0), 3), Some(2));
        assert_eq!(step("a", Some(0), 3), None);
        assert_eq!(step("ArrowDown", None, 0), None);
    }

    #[test]
    fn finds_the_next_text_with_a_letter() {
        let texts = ["Osaka", "tokyo", "Oita"].map(String::from);
        assert_eq!(starting("o", &texts, None), Some(0));
        assert_eq!(starting("o", &texts, Some(0)), Some(2));
        assert_eq!(starting("o", &texts, Some(2)), Some(0));
        assert_eq!(starting("x", &texts, None), None);
        assert_eq!(starting("Shift", &texts, None), None);
    }
}

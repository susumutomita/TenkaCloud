//! The mark of TenkaCloud.

use leptos::prelude::*;

/// A summit below a bar.
fn summit(color: &'static str) -> impl IntoView {
    view! {
        <rect x="26" y="24" width="68" height="12" rx="6" fill=color></rect>
        <path
            d="M26 90 L60 48 L94 90"
            fill="none"
            stroke=color
            stroke-width="13"
            stroke-linecap="round"
            stroke-linejoin="round"
        ></path>
    }
}

/// The mark in the color of the text around it.
#[component]
pub fn BrandMark(#[prop(optional, default = 24)] size: u32) -> impl IntoView {
    view! {
        <svg viewBox="0 0 120 120" width=size height=size aria-hidden="true" focusable="false">
            {summit("currentColor")}
        </svg>
    }
}

/// The mark on its tile, as the icon of an application.
#[component]
pub fn AppIcon(class: &'static str) -> impl IntoView {
    view! {
        <svg
            class=class
            viewBox="0 0 120 120"
            width="32"
            height="32"
            role="img"
            aria-label="TenkaCloud"
        >
            <rect width="120" height="120" rx="26" fill="#1d1d1f"></rect>
            {summit("#ffffff")}
        </svg>
    }
}

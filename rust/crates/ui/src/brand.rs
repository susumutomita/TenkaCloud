//! The mark of TenkaCloud.

use leptos::prelude::*;

/// The mark in the color of the text around it.
#[component]
pub fn BrandMark(#[prop(optional, default = 24)] size: u32) -> impl IntoView {
    view! {
        <svg viewBox="0 0 120 120" width=size height=size aria-hidden="true" focusable="false">
            <rect x="26" y="24" width="68" height="12" rx="6" fill="currentColor"></rect>
            <path
                d="M26 90 L60 48 L94 90"
                fill="none"
                stroke="currentColor"
                stroke-width="13"
                stroke-linecap="round"
                stroke-linejoin="round"
            ></path>
        </svg>
    }
}

/// The mark on its dark tile, with the name of the event or of TenkaCloud.
#[component]
pub fn Brand(#[prop(into)] title: String) -> impl IntoView {
    view! {
        <span class="brand">
            <span class="tile">
                <BrandMark size=28 />
            </span>
            {title}
        </span>
    }
}

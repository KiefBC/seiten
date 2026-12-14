use super::*;

const PAGES: [(&str, &str, &str); 4] = [
    ("home", "Home", "/"),
    ("library", "Library", "/?tab=library"),
    ("calendar", "Calendar", "/?tab=calendar"),
    ("book", "Guides", "/?tab=guides"),
];

#[component]
pub(super) fn SiteHeader(
    active: Signal<&'static str>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let drawer = NodeRef::<leptos::html::Dialog>::new();
    let close = move || {
        if let Some(dialog) = drawer.get() {
            dialog.close();
        }
    };
    view! {
        <header>
            <div class="wrap bar">
                <div class="site-brand">
                    <button
                        class="menu-trigger"
                        aria-label="Open menu"
                        aria-haspopup="dialog"
                        aria-controls="site-menu"
                        on:click=move |_| {
                            if let Some(dialog) = drawer.get() {
                                let _ = dialog.show_modal();
                            }
                        }
                    >
                        <Icon name="menu" />
                    </button>
                    <a class="brand" href="/">
                        <img alt="" src="/seiten.svg" />
                        "Seiten"
                    </a>
                </div>
                <nav aria-label="Main">
                    {PAGES.into_iter().map(|(icon, name, href)| view! {
                        <a class:active=move || active.get() == icon href=href>
                            <Icon name=icon />
                            {name}
                        </a>
                    }).collect_view()}
                </nav>
                {children.map(|content| content())}
            </div>
        </header>
        <dialog
            id="site-menu"
            node_ref=drawer
            aria-label="Site menu"
            on:click=move |ev| {
                if event_target::<leptos::web_sys::Element>(&ev).tag_name() == "DIALOG" {
                    close();
                }
            }
        >
            <div class="drawer">
                <div class="drawer-heading">
                    <span class="brand"><img alt="" src="/seiten.svg" />"Seiten"</span>
                    <button class="menu-trigger" aria-label="Close menu" on:click=move |_| close()>
                        <Icon name="close" />
                    </button>
                </div>
                {PAGES.into_iter().chain([("settings", "Settings", "/settings")])
                    .map(|(icon, name, href)| view! {
                        <a
                            href=href
                            aria-current=move || (active.get() == icon).then_some("page")
                            on:click=move |_| close()
                        >
                            <Icon name=icon />
                            {name}
                        </a>
                    }).collect_view()}
            </div>
        </dialog>
    }
}

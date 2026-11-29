//! Tests for application shell state (pure Rust, no display required).

use maintainer_app::state::{AppIntent, AppState, FOOTER_PAGES, NAVIGATION_GROUPS, Page};

#[test]
fn default_state_starts_on_home() {
    let state = AppState::default();
    assert_eq!(state.active_page, Page::Home);
    assert!(state.window_visible);
}

#[test]
fn navigation_selects_requested_page() {
    let mut state = AppState::default();
    state.reduce(AppIntent::Navigate(Page::Storage));
    assert_eq!(state.active_page, Page::Storage);
}

#[test]
fn navigation_to_all_pages() {
    let mut state = AppState::default();
    for &page in Page::ALL {
        state.reduce(AppIntent::Navigate(page));
        assert_eq!(state.active_page, page);
    }
}

#[test]
fn unified_six_page_navigation_structure() {
    let expected = [
        Page::Home,
        Page::Activity,
        Page::Storage,
        Page::Updates,
        Page::Health,
        Page::Settings,
    ];
    assert_eq!(Page::ALL, &expected);
}

#[test]
fn window_visibility_updates_state() {
    let mut state = AppState::default();
    state.reduce(AppIntent::WindowVisibilityChanged(false));
    assert!(!state.window_visible);
    state.reduce(AppIntent::WindowVisibilityChanged(true));
    assert!(state.window_visible);
}

#[test]
fn retry_capability_does_not_change_active_page() {
    let mut state = AppState::default();
    state.reduce(AppIntent::Navigate(Page::Activity));
    state.reduce(AppIntent::RetryCapability("temperature"));
    assert_eq!(state.active_page, Page::Activity);
}

#[test]
fn navigation_groups_cover_all_non_footer_pages() {
    let mut group_pages: Vec<Page> = NAVIGATION_GROUPS
        .iter()
        .flat_map(|g| g.pages.iter().copied())
        .collect();
    group_pages.extend_from_slice(FOOTER_PAGES);
    group_pages.sort_by_key(|p| *p as u8);

    let mut all_pages: Vec<Page> = Page::ALL.to_vec();
    all_pages.sort_by_key(|p| *p as u8);

    assert_eq!(group_pages, all_pages);
}

#[test]
fn page_labels_and_symbols_are_nonempty() {
    for &page in Page::ALL {
        assert!(!page.label().is_empty(), "{page:?} has empty label");
        assert!(!page.symbol().is_empty(), "{page:?} has empty symbol");
    }
}

#[test]
fn settings_is_in_footer() {
    assert!(FOOTER_PAGES.contains(&Page::Settings));
}

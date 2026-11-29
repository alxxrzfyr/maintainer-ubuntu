/// Application page enumeration.
///
/// Each variant maps to one top-level destination in the navigation sidebar.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Home,
    Activity,
    Storage,
    Updates,
    Health,
    Settings,
}

impl Page {
    /// All pages in navigation order.
    pub const ALL: &'static [Page] = &[
        Page::Home,
        Page::Activity,
        Page::Storage,
        Page::Updates,
        Page::Health,
        Page::Settings,
    ];

    /// Human-readable label for the page.
    pub fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Activity => "Activity",
            Page::Storage => "Storage",
            Page::Updates => "Updates",
            Page::Health => "Health",
            Page::Settings => "Settings",
        }
    }

    /// Concise monochrome geometric indicator used in the sidebar.
    pub fn symbol(self) -> &'static str {
        match self {
            Page::Home => "H",
            Page::Activity => "A",
            Page::Storage => "S",
            Page::Updates => "U",
            Page::Health => "+",
            Page::Settings => "*",
        }
    }
}

/// Active tab within the Activity page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActivityTab {
    #[default]
    System,
    Processes,
    Network,
}

impl ActivityTab {
    pub const ALL: &'static [ActivityTab] = &[
        ActivityTab::System,
        ActivityTab::Processes,
        ActivityTab::Network,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ActivityTab::System => "System",
            ActivityTab::Processes => "Processes",
            ActivityTab::Network => "Network",
        }
    }
}

/// Active tab within the Health page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HealthTab {
    #[default]
    Overview,
    Drives,
    Hardware,
}

impl HealthTab {
    pub const ALL: &'static [HealthTab] =
        &[HealthTab::Overview, HealthTab::Drives, HealthTab::Hardware];

    pub fn label(self) -> &'static str {
        match self {
            HealthTab::Overview => "System Health",
            HealthTab::Drives => "Drive Health",
            HealthTab::Hardware => "Hardware",
        }
    }
}

/// Typed user intents that drive shell state transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppIntent {
    /// Navigate to a specific page.
    Navigate(Page),
    /// Window visibility changed (e.g., hidden/shown).
    WindowVisibilityChanged(bool),
    /// Retry a capability by its identifier.
    RetryCapability(&'static str),
}

/// Presentation state of the application shell.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Currently active page.
    pub active_page: Page,
    /// Active tab on the Activity page.
    pub activity_tab: ActivityTab,
    /// Active tab on the Health page.
    pub health_tab: HealthTab,
    /// Whether the window is currently visible.
    pub window_visible: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            active_page: Page::Home,
            activity_tab: ActivityTab::System,
            health_tab: HealthTab::Overview,
            window_visible: true,
        }
    }
}

impl AppState {
    /// Apply an intent and update state.
    pub fn reduce(&mut self, intent: AppIntent) {
        match intent {
            AppIntent::Navigate(page) => {
                self.active_page = page;
            }
            AppIntent::WindowVisibilityChanged(visible) => {
                self.window_visible = visible;
            }
            AppIntent::RetryCapability(_id) => {}
        }
    }
}

/// Navigation group definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationGroup {
    /// Group label.
    pub label: &'static str,
    /// Pages in this group.
    pub pages: &'static [Page],
}

/// Navigation groups in sidebar order.
pub const NAVIGATION_GROUPS: &[NavigationGroup] = &[
    NavigationGroup {
        label: "General",
        pages: &[Page::Home, Page::Activity],
    },
    NavigationGroup {
        label: "Maintenance",
        pages: &[Page::Storage, Page::Updates, Page::Health],
    },
];

/// Footer pages (displayed separately at bottom of sidebar).
pub const FOOTER_PAGES: &[Page] = &[Page::Settings];

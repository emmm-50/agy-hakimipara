//! Only the original checked-in console and view files are addressable.
use std::sync::LazyLock;
pub(crate) static PAGE: LazyLock<&str> =
    LazyLock::new(|| super::portable::page(include_str!("../../../../public/console.html")));
macro_rules! views {
    ($($name:literal),*) => {
        pub(crate) static VIEWS:LazyLock<Vec<(&str,&str)>>=LazyLock::new(||vec![$(
            (concat!("/views/",$name,".js"),super::portable::script($name,include_str!(concat!("../../../../public/views/",$name,".js"))))
        ),*]);
    }
}
views!(
    "core",
    "persona",
    "models",
    "sessions",
    "social-v2",
    "slang-security",
    "router",
    "usage",
    "live",
    "onboarding",
    "memory",
    "updater-shared",
    "bilibili",
    "douyin",
    "liquid-glass"
);

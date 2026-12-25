//! Only the original checked-in console and view files are addressable.
pub(crate) const PAGE: &str = include_str!("../../../../public/console.html");
macro_rules! views {
    ($($name:literal),*) => {
        pub(crate) const VIEWS:&[(&str,&str)]=&[$(
            (concat!("/views/",$name,".js"),include_str!(concat!("../../../../public/views/",$name,".js")))
        ),*];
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

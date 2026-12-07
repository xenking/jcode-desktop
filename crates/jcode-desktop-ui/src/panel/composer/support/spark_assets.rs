//! The Spark reasoning-effort marks, low to max, as 16x16 monochrome SVGs.
//! Their black paint is only an alpha mask; the caller's text color inks them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SparkLevel {
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl SparkLevel {
    pub(super) fn svg(self) -> &'static [u8] {
        match self {
            Self::Low => include_bytes!("icons/effort-low.svg"),
            Self::Medium => include_bytes!("icons/effort-medium.svg"),
            Self::High => include_bytes!("icons/effort-high.svg"),
            Self::XHigh => include_bytes!("icons/effort-xhigh.svg"),
            Self::Max => include_bytes!("icons/effort-max.svg"),
        }
    }
}

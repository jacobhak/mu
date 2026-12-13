//! Screenshot fixture for an inline pending comment and the review form.
use super::Scene;
use crate::theme::metrics;

pub fn scenes() -> Vec<Scene> {
    vec![Scene {
        area: "PR review",
        name: "Submit review beside the diff",
        width: metrics::FLOAT_W + metrics::LEFT_BAR_W,
        height: 630.,
        light: true,
        build: crate::pr_diff::sample_review,
    }]
}

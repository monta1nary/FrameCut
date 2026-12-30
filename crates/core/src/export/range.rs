//! Whether a cut can be exported, and what to say when it cannot.

/// Why a selection cannot be exported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeProblem {
    /// Not numbers at all, or a file of no length.
    Invalid,
    /// Both brackets at one place, or the end before the start.
    Empty,
    /// The selection begins at the very end or runs past it.
    PastEnd,
}

/// A selection may end this far past the file's stated end: the streams of a
/// file seldom end exactly together.
pub(super) const PAST_END_SLACK: f64 = 0.5;

/// Whether `start..end` of a file `duration` long, with frames `frame` long,
/// can be exported. The editor greys «Экспорт» out with the reason; an
/// export checks again.
pub fn check_range(start: f64, end: f64, duration: f64, frame: f64) -> Result<(), RangeProblem> {
    if !(start.is_finite() && end.is_finite() && duration.is_finite())
        || duration <= 0.0
        || start < -PAST_END_SLACK
    {
        return Err(RangeProblem::Invalid);
    }
    let frame = if frame.is_finite() && frame > 0.0 {
        frame
    } else {
        1.0 / 30.0
    };
    if end - start < frame / 2.0 {
        return Err(RangeProblem::Empty);
    }
    if start >= duration - frame / 2.0 || end > duration + PAST_END_SLACK.max(frame) {
        return Err(RangeProblem::PastEnd);
    }
    Ok(())
}

/// [`RangeProblem`] in words, with what to do about it.
pub fn explain_range(problem: RangeProblem, duration: f64) -> String {
    match problem {
        RangeProblem::Invalid => crate::i18n::t("range.invalid").into(),
        RangeProblem::Empty => crate::i18n::t("range.empty").into(),
        RangeProblem::PastEnd => crate::tr!(
            "range.past_end",
            duration = crate::timefmt::timecode(duration.max(0.0))
        ),
    }
}

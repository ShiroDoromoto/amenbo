// How many cards an open column of the board holds at most. Core cuts the column there (`GROUPED_PAGE`), and the
// rest are one press away in the list view.
//
// The columns must not grow the DOM without bound. `.column` is not a scroll container (it simply gets taller)
// and cards are variable-height, so pixel windowing has nothing to bite on. boardFlip derives its animation
// backstop from this (a status change reflows at most two columns).
export const BOARD_COLUMN_CAP = 50;

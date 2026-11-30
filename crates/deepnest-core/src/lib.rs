//! Deepnest's nesting engine in pure Rust.
//!
//! Parts are packed by their true outline: for every pair of parts a no-fit polygon
//! (computed as a Minkowski sum) describes where one may sit next to the other, a greedy
//! placement puts parts down one by one, and a genetic algorithm searches over the
//! insertion order and the rotation of every part.
//!
//! ```
//! use deepnest_core::{Config, PartInput, Polygon, nest};
//!
//! let parts = vec![
//!     PartInput { polygon: Polygon::rect(0.0, 0.0, 100.0, 100.0), quantity: 1, is_sheet: true },
//!     PartInput { polygon: Polygon::rect(0.0, 0.0, 50.0, 50.0), quantity: 4, is_sheet: false },
//! ];
//! let result = nest(&parts, Config::default(), 1).unwrap();
//! assert_eq!(result.placed, 4);
//! assert_eq!(result.sheets.len(), 1);
//! ```

pub mod clip;
pub mod ga;
pub mod geom;
pub mod nest;
pub mod nfp;
pub mod place;

pub use geom::{Bounds, Motion, Point, Polygon, Ring};
pub use nest::{Config, NestError, NestResult, Nester, PartInput, Placement, PlacementType, SheetResult, nest};

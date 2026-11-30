//! The nesting driver: prepares parts, runs the genetic algorithm and keeps the best layouts.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::clip;
use crate::ga::GeneticAlgorithm;
use crate::geom::{Motion, Polygon, Ring, clean_ring, convex_hull, ring_area, simplify_ring};
use crate::nfp::NfpCache;
use crate::place::{Item, SheetInstance, place_parts};

/// What the placement step tries to minimise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlacementType {
    /// Keep the nest narrow, so the leftover strip stays usable.
    Gravity,
    /// Smallest bounding rectangle.
    Box,
    /// Smallest convex hull ("squeeze").
    ConvexHull,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Maximum deviation allowed when curves and outlines are approximated, in drawing units.
    pub curve_tolerance: f64,
    /// Minimum gap between parts, in drawing units.
    pub spacing: f64,
    /// Number of orientations to try per part (4 = every 90 degrees).
    pub rotations: u32,
    pub population_size: usize,
    /// Mutation chance per gene, in percent.
    pub mutation_rate: f64,
    pub placement_type: PlacementType,
    /// Reward layouts in which parts share cut lines.
    pub merge_lines: bool,
    /// How much a shared cut line is worth relative to material, 0..1.
    pub time_ratio: f64,
    /// Nest the convex hull of each part instead of its true outline (fast, wasteful).
    pub simplify: bool,
    pub overlap_tolerance: f64,
    /// Drawing units per inch; only used to size the "long edge" threshold for line merging.
    pub scale: f64,
    /// Seed of the random generator; the same seed gives the same sequence of layouts.
    pub seed: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            curve_tolerance: 0.3,
            spacing: 0.0,
            rotations: 4,
            population_size: 10,
            mutation_rate: 10.0,
            placement_type: PlacementType::Gravity,
            merge_lines: true,
            time_ratio: 0.5,
            simplify: false,
            overlap_tolerance: 0.0001,
            scale: 96.0,
            seed: 0x5EED_DEE9,
        }
    }
}

/// A part or sheet handed to the nester.
#[derive(Debug, Clone)]
pub struct PartInput {
    pub polygon: Polygon,
    pub quantity: usize,
    /// Sheets are the material parts get placed on.
    pub is_sheet: bool,
}

/// Where one copy of a part ends up: apply `motion` to the part's original geometry to
/// get its position in the coordinate system of the sheet's drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// Index into the list of parts given to [`Nester::new`].
    pub source: usize,
    /// Unique id of this copy.
    pub id: usize,
    pub motion: Motion,
    /// When set, the part is flipped left to right (its x coordinates negated) before
    /// `motion` is applied. The nester itself never sets this; it is used for sheets that
    /// are mirrored as a whole.
    #[serde(default)]
    pub mirrored: bool,
}

impl Placement {
    /// Where a point of the part's original geometry ends up.
    pub fn apply(&self, p: crate::geom::Point) -> crate::geom::Point {
        let p = if self.mirrored { crate::geom::Point::new(-p.x, p.y) } else { p };
        self.motion.apply(p)
    }

    /// The part's polygon at its placed position.
    pub fn place(&self, polygon: &Polygon) -> Polygon {
        let ring = |r: &Ring| r.iter().map(|p| self.apply(*p)).collect::<Ring>();
        Polygon { outer: ring(&polygon.outer), holes: polygon.holes.iter().map(ring).collect() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetResult {
    /// Index of the sheet in the list of parts given to [`Nester::new`].
    pub sheet_source: usize,
    /// Which copy of that sheet (0-based).
    pub sheet_instance: usize,
    pub placements: Vec<Placement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NestResult {
    /// Lower is better.
    pub fitness: f64,
    pub sheets: Vec<SheetResult>,
    pub placed: usize,
    pub total: usize,
    /// Ids of the copies that did not fit on any sheet.
    pub unplaced: Vec<usize>,
    /// Material area of the placed parts.
    pub placed_area: f64,
    /// Material area of the sheets in use.
    pub sheet_area: f64,
    /// `placed_area / sheet_area` in percent.
    pub utilisation: f64,
    /// Total length of cut lines shared between neighbouring parts.
    pub merged_length: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NestError {
    NoParts,
    NoSheets,
}

impl fmt::Display for NestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NestError::NoParts => write!(f, "there are no parts to nest"),
            NestError::NoSheets => write!(f, "there is no sheet to nest on; mark a part as sheet or add one"),
        }
    }
}

impl std::error::Error for NestError {}

/// Offset a ring by `delta` and reduce its vertex count within `tolerance`, such that the
/// result never cuts into (`outward`) or never sticks out of (`!outward`) the exact offset.
fn fit_ring(ring: &[crate::geom::Point], delta: f64, outward: bool, tolerance: f64) -> Vec<Ring> {
    let ring = clean_ring(ring, 1e-9);
    if ring.len() < 3 {
        return Vec::new();
    }
    let simple = simplify_ring(&ring, tolerance);
    if simple.len() == ring.len() {
        return clip::offset_ring(&ring, delta);
    }
    let pad = if outward { tolerance } else { -tolerance };
    clip::offset_ring(&ring, delta + pad)
        .into_iter()
        .filter_map(|r| clip::clean_outline(&simplify_ring(&r, tolerance)))
        .collect()
}

/// Turn a drawn outline into the polygon that is actually nested: spacing applied and
/// vertex count reduced.
pub fn prepare_polygon(polygon: &Polygon, is_sheet: bool, config: &Config) -> Option<Polygon> {
    let tol = config.curve_tolerance.max(1e-6);
    let half = 0.5 * config.spacing.max(0.0);
    let outer_src = clip::clean_outline(&polygon.outer)?;

    // parts grow by half the spacing and their holes shrink; sheets do the opposite
    let (outer_delta, hole_delta) = if is_sheet { (-half, half) } else { (half, -half) };
    let mut outer = fit_ring(&outer_src, outer_delta, !is_sheet, tol)
        .into_iter()
        .max_by(|a, b| ring_area(a).total_cmp(&ring_area(b)))?;
    if config.simplify && !is_sheet {
        outer = convex_hull(&outer);
    }
    if outer.len() < 3 || ring_area(&outer) <= 0.0 {
        return None;
    }

    let mut holes = Vec::new();
    for hole in &polygon.holes {
        if let Some(h) = clip::clean_outline(hole) {
            holes.extend(fit_ring(&h, hole_delta, is_sheet, tol).into_iter().filter(|r| ring_area(r) > tol * tol));
        }
    }
    Some(Polygon { outer, holes })
}

/// Runs the search. Call [`Nester::step`] repeatedly; every call evaluates one
/// generation of layouts.
pub struct Nester {
    config: Config,
    cache: Arc<NfpCache>,
    items: Vec<Item>,
    sheets: Vec<SheetInstance>,
    ga: GeneticAlgorithm,
    results: Vec<NestResult>,
    generation: usize,
    evaluated: usize,
    /// Parts that had to be left out because their outline is degenerate.
    pub skipped: Vec<usize>,
}

/// How many of the best layouts are kept.
const KEEP_RESULTS: usize = 10;

impl Nester {
    pub fn new(parts: &[PartInput], config: Config) -> Result<Self, NestError> {
        let mut sources: Vec<Polygon> = Vec::with_capacity(parts.len());
        let mut items = Vec::new();
        let mut sheets = Vec::new();
        let mut skipped = Vec::new();

        for (index, part) in parts.iter().enumerate() {
            match prepare_polygon(&part.polygon, part.is_sheet, &config) {
                Some(prepared) => {
                    if part.is_sheet {
                        for instance in 0..part.quantity {
                            sheets.push(SheetInstance {
                                source: index,
                                instance,
                                area: prepared.outer_area(),
                                material_area: part.polygon.material_area(),
                            });
                        }
                    } else {
                        for _ in 0..part.quantity {
                            items.push(Item {
                                id: items.len(),
                                source: index,
                                area: prepared.outer_area(),
                                material_area: part.polygon.material_area(),
                            });
                        }
                    }
                    sources.push(prepared);
                }
                None => {
                    if part.quantity > 0 {
                        skipped.push(index);
                    }
                    sources.push(Polygon::default());
                }
            }
        }

        if items.is_empty() {
            return Err(NestError::NoParts);
        }
        if sheets.is_empty() {
            return Err(NestError::NoSheets);
        }

        // seed with decreasing area
        let mut adam: Vec<usize> = (0..items.len()).collect();
        adam.sort_by(|&a, &b| items[b].area.total_cmp(&items[a].area));

        let ga = GeneticAlgorithm::new(adam, config.population_size, config.mutation_rate, config.rotations, config.seed);
        let cache = Arc::new(NfpCache::new(sources, 0.5 * config.scale));

        Ok(Nester { config, cache, items, sheets, ga, results: Vec::new(), generation: 0, evaluated: 0, skipped })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The polygon that is actually nested for part `source` (spacing and simplification applied).
    pub fn prepared(&self, source: usize) -> &Polygon {
        self.cache.source(source)
    }

    /// Best layouts found so far, best first.
    pub fn results(&self) -> &[NestResult] {
        &self.results
    }

    pub fn best(&self) -> Option<&NestResult> {
        self.results.first()
    }

    /// Number of completed generations.
    pub fn generation(&self) -> usize {
        self.generation
    }

    /// Number of layouts evaluated so far.
    pub fn evaluated(&self) -> usize {
        self.evaluated
    }

    pub fn part_count(&self) -> usize {
        self.items.len()
    }

    /// Evaluate the current generation on all CPU cores, then breed the next one.
    /// Returns true when a new best layout was found. Setting `cancel` makes it return early.
    pub fn step(&mut self, cancel: &AtomicBool) -> bool {
        let cache = &self.cache;
        let items = &self.items;
        let sheets = &self.sheets;
        let config = &self.config;

        let outcomes: Vec<(usize, Option<NestResult>)> = self
            .ga
            .population
            .par_iter()
            .enumerate()
            .filter(|(_, ind)| ind.fitness.is_none())
            .map(|(index, ind)| {
                let order: Vec<(usize, f64)> = ind.order.iter().copied().zip(ind.rotation.iter().copied()).collect();

                // Compute the NFPs this layout is going to ask for up front, in parallel.
                let mut seen = HashSet::new();
                let mut wanted = Vec::new();
                for (j, &(b, b_rot)) in order.iter().enumerate() {
                    for &(a, a_rot) in &order[..j] {
                        let key = (items[a].source, a_rot.to_bits(), items[b].source, b_rot.to_bits());
                        if seen.insert(key) && !cache.has_nfp(items[a].source, a_rot, items[b].source, b_rot) {
                            wanted.push((items[a].source, a_rot, items[b].source, b_rot));
                        }
                    }
                }
                wanted.par_iter().for_each(|&(a, a_rot, b, b_rot)| {
                    if !cancel.load(Ordering::Relaxed) {
                        cache.nfp(a, a_rot, b, b_rot);
                    }
                });

                (index, place_parts(cache, sheets, items, &order, config, cancel))
            })
            .collect();

        let mut improved = false;
        let mut cancelled = false;
        for (index, outcome) in outcomes {
            let Some(result) = outcome else {
                cancelled = true;
                continue;
            };
            self.ga.population[index].fitness = Some(result.fitness);
            self.evaluated += 1;

            // keep the best layouts sorted by fitness, each distinct one once
            if self.results.iter().any(|r| r.fitness == result.fitness) {
                continue;
            }
            let at = self.results.iter().position(|r| r.fitness > result.fitness).unwrap_or(self.results.len());
            if at < KEEP_RESULTS {
                self.results.insert(at, result);
                self.results.truncate(KEEP_RESULTS);
                improved |= at == 0;
            }
        }

        if !cancelled && self.ga.population.iter().all(|i| i.fitness.is_some()) {
            self.ga.next_generation();
            self.generation += 1;
        }
        improved
    }
}

/// Convenience: run the nester for a fixed number of generations.
pub fn nest(parts: &[PartInput], config: Config, generations: usize) -> Result<NestResult, NestError> {
    let mut nester = Nester::new(parts, config)?;
    let cancel = AtomicBool::new(false);
    for _ in 0..generations.max(1) {
        nester.step(&cancel);
    }
    Ok(nester.best().cloned().expect("at least one layout is evaluated"))
}

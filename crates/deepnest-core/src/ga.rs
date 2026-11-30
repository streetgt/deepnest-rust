//! The genetic algorithm that searches over insertion order and part rotation.

/// Small deterministic PRNG (splitmix64) so that nests are reproducible from a seed.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.unit() * n as f64) as usize).min(n.saturating_sub(1))
    }
}

/// One candidate solution: the order in which parts are inserted and the rotation
/// each one starts with.
#[derive(Debug, Clone)]
pub struct Individual {
    /// Item ids, in insertion order.
    pub order: Vec<usize>,
    /// Rotation in degrees, parallel to `order`.
    pub rotation: Vec<f64>,
    /// Lower is better. `None` until evaluated.
    pub fitness: Option<f64>,
}

pub struct GeneticAlgorithm {
    pub population: Vec<Individual>,
    /// Chance in percent that a gene mutates.
    mutation_rate: f64,
    rotations: u32,
    rng: Rng,
}

impl GeneticAlgorithm {
    /// `adam` is the seed ordering (largest parts first works well).
    pub fn new(adam: Vec<usize>, population_size: usize, mutation_rate: f64, rotations: u32, seed: u64) -> Self {
        // Start from the drawing's own orientation; mutation explores the other angles.
        let first = Individual { rotation: vec![0.0; adam.len()], order: adam, fitness: None };
        let mut ga = GeneticAlgorithm {
            population: Vec::new(),
            mutation_rate,
            rotations: rotations.max(1),
            rng: Rng::new(seed),
        };
        let size = population_size.max(2);
        while ga.population.len() + 1 < size {
            let mutant = ga.mutate(&first);
            ga.population.push(mutant);
        }
        ga.population.insert(0, first);
        ga
    }

    fn mutate(&mut self, individual: &Individual) -> Individual {
        let mut clone = Individual {
            order: individual.order.clone(),
            rotation: individual.rotation.clone(),
            fitness: None,
        };
        let rate = 0.01 * self.mutation_rate;
        let n = clone.order.len();
        for i in 0..n {
            if self.rng.unit() < rate && i + 1 < n {
                clone.order.swap(i, i + 1);
                clone.rotation.swap(i, i + 1);
            }
            if self.rng.unit() < rate {
                clone.rotation[i] = self.rng.below(self.rotations as usize) as f64 * (360.0 / self.rotations as f64);
            }
        }
        clone
    }

    /// Single point crossover that keeps each child a permutation.
    fn mate(&mut self, male: &Individual, female: &Individual) -> (Individual, Individual) {
        let n = male.order.len();
        let cut = (self.rng.unit().clamp(0.1, 0.9) * (n.saturating_sub(1)) as f64).round() as usize;

        let cross = |head: &Individual, tail: &Individual| {
            let mut order: Vec<usize> = head.order[..cut].to_vec();
            let mut rotation: Vec<f64> = head.rotation[..cut].to_vec();
            let mut used = vec![false; n];
            for &id in &order {
                if id < n {
                    used[id] = true;
                }
            }
            for (i, &id) in tail.order.iter().enumerate() {
                if id >= n || !used[id] {
                    order.push(id);
                    rotation.push(tail.rotation[i]);
                }
            }
            Individual { order, rotation, fitness: None }
        };

        (cross(male, female), cross(female, male))
    }

    /// Pick an individual, biased towards the front of the (sorted) population.
    fn weighted_index(&mut self, exclude: Option<usize>) -> usize {
        let pool: Vec<usize> = (0..self.population.len()).filter(|i| Some(*i) != exclude).collect();
        let rand = self.rng.unit();
        let len = pool.len() as f64;
        let weight = 1.0 / len;
        let mut lower = 0.0;
        let mut upper = weight;
        for (i, &idx) in pool.iter().enumerate() {
            if rand > lower && rand < upper {
                return idx;
            }
            lower = upper;
            upper += 2.0 * weight * ((len - i as f64) / len);
        }
        pool[0]
    }

    /// Breed the next generation. Every individual must have been evaluated.
    pub fn next_generation(&mut self) {
        self.population
            .sort_by(|a, b| a.fitness.unwrap_or(f64::MAX).total_cmp(&b.fitness.unwrap_or(f64::MAX)));
        let size = self.population.len();
        // the fittest individual survives unchanged
        let mut next = vec![self.population[0].clone()];
        while next.len() < size {
            let m = self.weighted_index(None);
            let f = self.weighted_index(Some(m));
            let (male, female) = (self.population[m].clone(), self.population[f].clone());
            let (c1, c2) = self.mate(&male, &female);
            next.push(self.mutate(&c1));
            if next.len() < size {
                next.push(self.mutate(&c2));
            }
        }
        self.population = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_stay_permutations() {
        let mut ga = GeneticAlgorithm::new((0..25).collect(), 10, 50.0, 4, 7);
        for generation in 0..20 {
            for (i, ind) in ga.population.iter_mut().enumerate() {
                ind.fitness = Some(((i * 7 + generation) % 10) as f64 + 1.0);
            }
            ga.next_generation();
            assert_eq!(ga.population.len(), 10);
            for ind in &ga.population {
                let mut sorted = ind.order.clone();
                sorted.sort();
                assert_eq!(sorted, (0..25).collect::<Vec<_>>());
                assert_eq!(ind.rotation.len(), 25);
                assert!(ind.rotation.iter().all(|r| [0.0, 90.0, 180.0, 270.0].contains(r)));
            }
        }
    }
}

//! Deterministic-friendly RNG helpers over `rand`.

use rand::Rng;
use rand::SeedableRng;
use rand::rngs::StdRng;

/// Thin wrapper so every transform draws from one reproducible stream.
pub struct Rng2 {
    inner: StdRng,
}

impl Rng2 {
    /// `seed=None` draws fresh entropy (two runs give different files).
    #[must_use]
    pub fn new(seed: Option<u64>) -> Self {
        let inner = match seed {
            Some(s) => StdRng::seed_from_u64(s),
            None => StdRng::from_os_rng(),
        };
        Rng2 { inner }
    }

    /// Uniform f64 in [0,1).
    pub fn f(&mut self) -> f64 {
        self.inner.random()
    }

    /// Uniform f64 in [a,b).
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        self.inner.random_range(a..b)
    }

    /// Uniform i64 in [a,b] inclusive.
    pub fn range(&mut self, a: i64, b: i64) -> i64 {
        if b <= a {
            a
        } else {
            self.inner.random_range(a..=b)
        }
    }

    /// Uniform usize in [a,b] inclusive.
    pub fn usize_range(&mut self, a: usize, b: usize) -> usize {
        if b <= a {
            a
        } else {
            self.inner.random_range(a..=b)
        }
    }

    /// Random element of a slice.
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.usize_range(0, xs.len() - 1)]
    }

    /// True with probability p.
    pub fn chance(&mut self, p: f64) -> bool {
        self.f() < p
    }

    /// Fresh random bytes (LSB planes, padding, comments).
    pub fn fill(&mut self, buf: &mut [u8]) {
        self.inner.fill(buf);
    }

    /// Gaussian sample, mean 0, stddev `sigma` (Box-Muller).
    pub fn gauss(&mut self, sigma: f64) -> f64 {
        let u1 = (self.f() * 0.999_999_9).max(f64::EPSILON);
        let u2 = self.f();
        sigma *(-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_with_seed() {
        let mut a = Rng2::new(Some(42));
        let mut b = Rng2::new(Some(42));
        for _ in 0..50 {
            assert_eq!(a.f(), b.f());
        }
    }

    #[test]
    fn gauss_reasonable() {
        let mut r = Rng2::new(Some(1));
        let mut sum = 0.0;
        for _ in 0..2000 {
            sum += r.gauss(3.0);
        }
        assert!(sum.abs() / 2000.0 < 0.5);
    }
}

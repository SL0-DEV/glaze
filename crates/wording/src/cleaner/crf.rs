//! v3 wire order, shared with the trainer. Transitions are [from][to].
//! BOS is a virtual KEEP for the entry penalty. A deletion span is a maximal
//! contiguous non-KEEP run; its gate sums *all* non-KEEP paths in that interval,
//! with unrestricted context (not the product/minimum of token marginals).
use serde::Deserialize;

const NEG: f64 = f64::NEG_INFINITY;

struct Posteriors<const N: usize> {
    alpha: Vec<[f64; N]>,
    beta: Vec<[f64; N]>,
    z: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Crf<const N: usize> {
    pub start: Vec<f64>,
    pub end: Vec<f64>,
    pub trans: Vec<Vec<f64>>,
}

impl<const N: usize> Crf<N> {
    pub fn zeros() -> Self {
        Self {
            start: vec![0.; N],
            end: vec![0.; N],
            trans: vec![vec![0.; N]; N],
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.start.len() != N
            || self.end.len() != N
            || self.trans.len() != N
            || self.trans.iter().any(|r| r.len() != N)
            || self
                .start
                .iter()
                .chain(&self.end)
                .chain(self.trans.iter().flatten())
                .any(|x| !x.is_finite())
        {
            return Err("invalid cleanup CRF dimensions or non-finite weights".into());
        }
        Ok(())
    }

    pub fn viterbi(&self, emissions: &[[f32; N]]) -> Vec<usize> {
        if emissions.is_empty() {
            return Vec::new();
        }
        let mut prev =
            std::array::from_fn::<_, N, _>(|j| self.start[j] + f64::from(emissions[0][j]));
        let mut back = vec![[0usize; N]; emissions.len()];
        for (t, row) in emissions.iter().enumerate().skip(1) {
            prev = std::array::from_fn(|j| {
                let from = argmax((0..N).map(|i| prev[i] + self.trans[i][j]));
                back[t][j] = from;
                prev[from] + self.trans[from][j] + f64::from(row[j])
            });
        }
        let mut path = vec![0; emissions.len()];
        let last = path.len() - 1;
        path[last] = argmax((0..N).map(|i| prev[i] + self.end[i]));
        for t in (1..path.len()).rev() {
            path[t - 1] = back[t][path[t]];
        }
        path
    }

    fn forward(&self, row: &[f32; N], prev: &[f64; N], deleted: bool) -> [f64; N] {
        std::array::from_fn(|j| {
            if deleted && j == 0 {
                NEG
            } else {
                f64::from(row[j]) + lse((0..N).map(|i| prev[i] + self.trans[i][j]))
            }
        })
    }

    fn posteriors(&self, emissions: &[[f32; N]]) -> Option<Posteriors<N>> {
        let n = emissions.len();
        if n == 0 {
            return None;
        }
        let mut alpha = vec![[NEG; N]; n];
        alpha[0] = std::array::from_fn(|j| self.start[j] + f64::from(emissions[0][j]));
        for t in 1..n {
            alpha[t] = self.forward(&emissions[t], &alpha[t - 1], false);
        }
        let mut beta = vec![[NEG; N]; n];
        beta[n - 1].copy_from_slice(&self.end);
        for t in (0..n - 1).rev() {
            beta[t] = std::array::from_fn(|i| {
                lse((0..N)
                    .map(|j| self.trans[i][j] + f64::from(emissions[t + 1][j]) + beta[t + 1][j]))
            });
        }
        let z = lse((0..N).map(|i| alpha[n - 1][i] + self.end[i]));
        z.is_finite().then_some(Posteriors { alpha, beta, z })
    }

    pub fn gated(&self, emissions: &[[f32; N]], floor: f64) -> Vec<usize> {
        let mut path = self.viterbi(emissions);
        if path.is_empty() {
            return path;
        }
        let Some(Posteriors { alpha, beta, z }) = self.posteriors(emissions) else {
            return vec![0; path.len()];
        };
        let n = path.len();
        let mut a = 0;
        while a < n {
            if path[a] == 0 {
                a += 1;
                continue;
            }
            let b = (a..n).find(|&t| path[t] == 0).unwrap_or(n);
            let mut restricted = alpha[a];
            restricted[0] = NEG;
            for row in &emissions[a + 1..b] {
                restricted = self.forward(row, &restricted, true);
            }
            let mass = lse((1..N).map(|j| restricted[j] + beta[b - 1][j]));
            if (mass - z).exp() < floor {
                path[a..b].fill(0);
            }
            a = b;
        }
        path
    }

    /// Gate each BIO span `[B_k, I_k, ...]` in the Viterbi path by its exact
    /// marginal posterior `P(Y_{a..b} = [B_k, I_k, ...] | X)`, with unrestricted
    /// context outside `[a, b)`.
    pub fn gated_bio(&self, emissions: &[[f32; N]], floor: f64) -> Vec<usize> {
        let mut path = self.viterbi(emissions);
        if path.is_empty() {
            return path;
        }
        let Some(Posteriors { alpha, beta, z }) = self.posteriors(emissions) else {
            return vec![0; path.len()];
        };
        let n = path.len();
        let mut a = 0;
        while a < n {
            if path[a].is_multiple_of(2) {
                path[a] = 0;
                a += 1;
                continue;
            }
            let inside = path[a] + 1;
            let mut b = a + 1;
            let mut internal = 0.0;
            while b < n && path[b] == inside {
                internal += self.trans[path[b - 1]][inside] + f64::from(emissions[b][inside]);
                b += 1;
            }
            let mass = alpha[a][path[a]] + internal + beta[b - 1][path[b - 1]];
            if (mass - z).exp() < floor {
                path[a..b].fill(0);
            }
            a = b;
        }
        path
    }
}

fn argmax(values: impl Iterator<Item = f64>) -> usize {
    let mut best = (0, NEG);
    for (i, x) in values.enumerate() {
        if x > best.1 {
            best = (i, x);
        }
    }
    best.0
}

fn lse(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(NEG, |a, b| {
        if a == NEG {
            b
        } else if b == NEG {
            a
        } else {
            a.max(b) + (-(a - b).abs()).exp().ln_1p()
        }
    })
}

fn begins(j: usize) -> bool {
    matches!(j, 0 | 1 | 3 | 4 | 7 | 8 | 11)
}

pub fn action_allowed(i: usize, j: usize) -> bool {
    match i {
        4 | 5 => matches!(j, 5 | 6),
        8 | 9 => matches!(j, 9 | 10),
        11 | 12 => matches!(j, 12 | 13),
        1 | 2 => j == 2 || begins(j),
        13 | 14 => j == 14 || begins(j),
        _ => begins(j),
    }
}

pub fn action_crf(weights: &Crf<15>, keep_bias: f64) -> Crf<15> {
    let mut crf = weights.clone();
    for j in 0..15 {
        crf.start[j] = if begins(j) {
            crf.start[j] - if j != 0 { keep_bias } else { 0. }
        } else {
            NEG
        };
        if matches!(j, 4 | 5 | 8 | 9 | 11 | 12) {
            crf.end[j] = NEG;
        }
        for (i, row) in crf.trans.iter_mut().enumerate() {
            row[j] = if action_allowed(i, j) {
                row[j] - if i == 0 && j != 0 { keep_bias } else { 0. }
            } else {
                NEG
            };
        }
    }
    crf
}

pub fn span_crf() -> Crf<11> {
    let mut crf = Crf::zeros();
    for j in (2..11).step_by(2) {
        crf.start[j] = NEG;
        for (i, row) in crf.trans.iter_mut().enumerate() {
            if i != j && i != j - 1 {
                row[j] = NEG;
            }
        }
    }
    crf
}

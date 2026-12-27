//! What colours belong to a part of an image: a few clusters with their spread.

use crate::linear::{Matrix, Vector, add, apply, determinant, dot, eigen, scale, subtract};

/// The clusters of one model.
const CLUSTERS: usize = 5;

#[derive(Clone, Copy, Debug)]
struct Cluster {
    share: f64,
    mean: Vector,
    inverse: Matrix,
    size: f64,
}

/// A mixture of colours.
#[derive(Clone, Debug)]
pub struct Colours(Vec<Cluster>);

/// The variance that the grain of a photo adds to every cluster, in squared steps of 255.
const GRAIN: f64 = 4.0;

fn spread(colours: &[Vector], mean: &Vector) -> Matrix {
    let mut sum = [[0.0; 3]; 3];
    for colour in colours {
        let off = subtract(colour, mean);
        for row in 0..3 {
            for column in 0..3 {
                sum[row][column] += off[row] * off[column] / colours.len() as f64;
            }
        }
    }
    sum
}

fn mean(colours: &[Vector]) -> Vector {
    let sum = colours
        .iter()
        .fold([0.0; 3], |sum, colour| add(&sum, colour));
    scale(&sum, 1.0 / colours.len() as f64)
}

impl Colours {
    /// Learns the colours of some pixels, or gives `None` where there are none. The cluster that varies most is split along its longest axis until there are enough, so that the result depends only on the pixels and their order.
    #[must_use]
    pub fn learn(colours: Vec<Vector>) -> Option<Self> {
        if colours.is_empty() {
            return None;
        }
        let total = colours.len() as f64;
        let mut parts = vec![colours];
        while parts.len() < CLUSTERS {
            let widest = |part: &Vec<Vector>| {
                let own = mean(part);
                let [_, _, (most, axis)] = eigen(spread(part, &own));
                (most * part.len() as f64, own, axis)
            };
            let measured: Vec<_> = parts.iter().map(widest).collect();
            let split = (0..parts.len())
                .max_by(|one, two| measured[*one].0.total_cmp(&measured[*two].0))?;
            let (most, middle, axis) = measured[split];
            // Nothing is left to split but grain.
            if most <= GRAIN * parts[split].len() as f64 {
                break;
            }
            let part = parts.swap_remove(split);
            let (above, below): (Vec<_>, Vec<_>) = part
                .into_iter()
                .partition(|colour| dot(&subtract(colour, &middle), &axis) > 0.0);
            parts.extend([above, below]);
            parts.retain(|part| !part.is_empty());
        }
        let clusters = parts.iter().map(|part| {
            let own = mean(part);
            let mut matrix = spread(part, &own);
            for (index, row) in matrix.iter_mut().enumerate() {
                row[index] += GRAIN;
            }
            let mut inverse = [[0.0; 3]; 3];
            for (value, axis) in eigen(matrix) {
                for row in 0..3 {
                    for column in 0..3 {
                        inverse[row][column] += axis[row] * axis[column] / value;
                    }
                }
            }
            Cluster {
                share: part.len() as f64 / total,
                mean: own,
                inverse,
                size: determinant(&matrix).sqrt(),
            }
        });
        Some(Self(clusters.collect()))
    }

    /// How little a colour belongs to the model: the negative logarithm of its density.
    #[must_use]
    pub fn distance(&self, colour: &Vector) -> f64 {
        let costs = self.0.iter().map(|cluster| {
            let off = subtract(colour, &cluster.mean);
            dot(&off, &apply(&cluster.inverse, &off)) / 2.0 + cluster.size.ln() - cluster.share.ln()
        });
        costs.fold(f64::INFINITY, f64::min)
    }
}

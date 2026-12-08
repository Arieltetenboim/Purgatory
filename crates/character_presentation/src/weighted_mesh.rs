//! Minimal CPU weighted mesh for Master V1 LBS. No GPU, no arm-prototype paths.

use purgatory_skeleton::BoneIndex;

pub const MAX_INFLUENCES: usize = 4;
const WEIGHT_EPSILON: f32 = 1.0e-3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Influence {
    pub bone: BoneIndex,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightedVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    influences: [Influence; MAX_INFLUENCES],
    influence_count: u8,
}

impl WeightedVertex {
    #[must_use]
    pub fn new(
        position: [f32; 2],
        uv: [f32; 2],
        influences: [Influence; MAX_INFLUENCES],
        influence_count: u8,
    ) -> Self {
        Self {
            position,
            uv,
            influences,
            influence_count,
        }
    }

    #[must_use]
    pub fn influence_slice(&self) -> &[Influence] {
        &self.influences[..usize::from(self.influence_count)]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WeightedMesh {
    vertices: Vec<WeightedVertex>,
    indices: Vec<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshError {
    Empty,
    NonFinitePosition,
    NonFiniteUv,
    NonFiniteWeight,
    BoneOutOfRange,
    TriangleIndex,
    IndexCount,
    NegativeWeight,
    MissingInfluence,
    WeightsNotNormalized,
}

impl WeightedMesh {
    pub fn try_new(
        vertices: Vec<WeightedVertex>,
        indices: Vec<u16>,
        bone_count: usize,
    ) -> Result<Self, MeshError> {
        if vertices.is_empty() || indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if !indices.len().is_multiple_of(3) {
            return Err(MeshError::IndexCount);
        }
        for vertex in &vertices {
            if !vertex.position[0].is_finite() || !vertex.position[1].is_finite() {
                return Err(MeshError::NonFinitePosition);
            }
            if !vertex.uv[0].is_finite() || !vertex.uv[1].is_finite() {
                return Err(MeshError::NonFiniteUv);
            }
            if vertex.influence_count == 0 {
                return Err(MeshError::MissingInfluence);
            }
            let mut sum = 0.0;
            let mut effective = false;
            for influence in vertex.influence_slice() {
                if !influence.weight.is_finite() {
                    return Err(MeshError::NonFiniteWeight);
                }
                if influence.weight < 0.0 {
                    return Err(MeshError::NegativeWeight);
                }
                if influence.bone.as_usize() >= bone_count {
                    return Err(MeshError::BoneOutOfRange);
                }
                if influence.weight > WEIGHT_EPSILON {
                    effective = true;
                }
                sum += influence.weight;
            }
            if !effective {
                return Err(MeshError::MissingInfluence);
            }
            if (sum - 1.0).abs() > WEIGHT_EPSILON {
                return Err(MeshError::WeightsNotNormalized);
            }
        }
        for index in &indices {
            if usize::from(*index) >= vertices.len() {
                return Err(MeshError::TriangleIndex);
            }
        }
        Ok(Self { vertices, indices })
    }

    #[must_use]
    pub fn vertices(&self) -> &[WeightedVertex] {
        &self.vertices
    }

    #[must_use]
    pub fn indices(&self) -> &[u16] {
        &self.indices
    }
}

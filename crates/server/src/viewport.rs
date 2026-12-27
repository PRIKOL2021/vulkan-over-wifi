//! Preserve the static viewport and scissor of a post-processing pipeline.
//! A preceding 3D draw may have set different dynamic values for a larger target.
use anyhow::{ensure, Result};
use ash::vk;
use vkremote_wire::types::{DynamicState, PipelineDynamicStateData, PipelineViewportStateData,
                           Rect2D, Viewport};

pub(crate) fn viewport(v: &Viewport) -> vk::Viewport {
    vk::Viewport {
        x: v.x.to_f32(),
        y: v.y.to_f32(),
        width: v.width.to_f32(),
        height: v.height.to_f32(),
        min_depth: v.min_depth.to_f32(),
        max_depth: v.max_depth.to_f32(),
    }
}

pub(crate) fn scissor(s: &Rect2D) -> vk::Rect2D {
    vk::Rect2D {
        offset: vk::Offset2D { x: s.offset.x, y: s.offset.y },
        extent: vk::Extent2D { width: s.extent.width, height: s.extent.height },
    }
}

pub(crate) struct Bounds {
    pub viewports: Vec<vk::Viewport>,
    pub scissors: Vec<vk::Rect2D>,
    pub dynamic: Vec<vk::DynamicState>,
}

impl Bounds {
    pub fn from_wire(
        area: Option<&PipelineViewportStateData>,
        state: Option<&PipelineDynamicStateData>,
    ) -> Result<Self> {
        // The wire carries no count for a null pointer to dynamic data. Use the
        // static peer's count if available, or one for a fully dynamic pipeline.
        let mut viewports: Vec<_> = area
            .into_iter().flat_map(|v| &v.viewports).map(viewport).collect();
        let mut scissors: Vec<_> = area
            .into_iter().flat_map(|v| &v.scissors).map(scissor).collect();
        let declared = |kind| state.is_some_and(|s| s.dynamic_states.contains(&kind));
        let dynamic_v = declared(DynamicState::Viewport) || viewports.is_empty();
        let dynamic_s = declared(DynamicState::Scissor) || scissors.is_empty();
        if !dynamic_v && !dynamic_s {
            ensure!(viewports.len() == scissors.len(), "Mismatched static viewport/scissor counts");
        }
        let count = if !dynamic_v {
            viewports.len()
        } else if !dynamic_s {
            scissors.len()
        } else {
            viewports.len().max(scissors.len()).max(1)
        };
        let mut dynamic = Vec::new();
        if dynamic_v {
            dynamic.push(vk::DynamicState::VIEWPORT);
            let placeholder = vk::Viewport::default().width(1.0).height(1.0).max_depth(1.0);
            viewports = vec![placeholder; count];
        }
        if dynamic_s {
            dynamic.push(vk::DynamicState::SCISSOR);
            let placeholder = vk::Rect2D::default().extent(vk::Extent2D { width: 1, height: 1 });
            scissors = vec![placeholder; count];
        }
        Ok(Self { viewports, scissors, dynamic })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vkremote_wire::types::{Extent2D, Offset2D};

    fn fixed() -> PipelineViewportStateData {
        PipelineViewportStateData {
            viewports: vec![Viewport::new(0.0, 0.0, 1280.0, 720.0, 0.0, 1.0)],
            scissors: vec![Rect2D {
                offset: Offset2D { x: 1, y: 2 },
                extent: Extent2D { width: 1279, height: 718 },
            }],
        }
    }

    #[test]
    fn fullscreen_pass_does_not_inherit_the_scene_viewport() {
        let bounds = Bounds::from_wire(Some(&fixed()), None).unwrap();
        assert!(bounds.dynamic.is_empty());
        assert_eq!(bounds.viewports[0].width, 1280.0);
        assert_eq!(bounds.viewports[0].height, 720.0);
        assert_eq!(bounds.scissors[0].offset.y, 2);
        assert_eq!(bounds.scissors[0].extent.width, 1279);
    }

    #[test]
    fn scene_keeps_dynamic_state_even_with_unused_arrays() {
        let state = PipelineDynamicStateData {
            dynamic_states: vec![DynamicState::Viewport, DynamicState::Scissor],
        };
        for area in [None, Some(fixed())] {
            let b = Bounds::from_wire(area.as_ref(), Some(&state)).unwrap();
            assert!(b.dynamic == [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
            assert_eq!((b.viewports.len(), b.scissors.len()), (1, 1));
        }
    }

    #[test]
    fn one_dynamic_peer_uses_static_count() {
        let mut area = fixed();
        area.scissors.push(area.scissors[0]);
        assert!(Bounds::from_wire(Some(&area), None).is_err());
        area.viewports.clear();
        let state = PipelineDynamicStateData { dynamic_states: vec![DynamicState::Viewport] };
        let b = Bounds::from_wire(Some(&area), Some(&state)).unwrap();
        assert!(b.dynamic == [vk::DynamicState::VIEWPORT]);
        assert_eq!(b.viewports.len(), 2);
        assert_eq!(b.scissors[1].offset.x, 1);
    }
}

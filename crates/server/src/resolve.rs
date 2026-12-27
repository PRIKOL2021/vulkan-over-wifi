//! Compatibility with the existing Windows client, which omitted
//! pResolveAttachments. Only the opt-in Quake3e offscreen pass is known.
//! Updated clients already send the reference and never need a correction.
use vkremote_wire::types::{
    AttachmentReference, AttachmentStoreOp, CreateRenderPassParams, Format, ImageLayout::*,
    PipelineBindPoint, SampleCount,
};

pub(super) fn restore(p: &mut CreateRenderPassParams, samples: u32, bgra8: bool) -> bool {
    let expected_color = match (samples, bgra8) {
        (4 | 8, false) => Format::Other(91), // RGBA16 UNORM
        (8, true) => Format::B8G8R8A8Unorm,
        _ => return false,
    };
    let [dst, z, src] = p.attachments.as_slice() else {
        return false;
    };
    let [s] = p.subpasses.as_mut_slice() else {
        return false;
    };
    if src.samples != SampleCount::from(samples)
        || z.samples != src.samples || dst.samples != SampleCount::Count1
        || dst.format != src.format || dst.format != expected_color
        || z.format != Format::D24UnormS8Uint
        || dst.store_op != AttachmentStoreOp::Store
        || dst.initial_layout != ShaderReadOnlyOptimal || dst.final_layout != ShaderReadOnlyOptimal
        || src.initial_layout != ColorAttachmentOptimal || src.final_layout != ColorAttachmentOptimal
        || z.initial_layout != DepthStencilAttachmentOptimal || z.final_layout != DepthStencilAttachmentOptimal
        || p.attachments.iter().any(|a| a.flags != 0)
        || s.flags != 0 || s.pipeline_bind_point != PipelineBindPoint::Graphics
        || !s.input_attachments.is_empty() || !s.preserve_attachments.is_empty()
        || !s.resolve_attachments.is_empty()
        || s.color_attachments != [AttachmentReference { attachment: 2, layout: ColorAttachmentOptimal }]
        || s.depth_stencil_attachment != Some(AttachmentReference { attachment: 1, layout: DepthStencilAttachmentOptimal })
    {
        return false;
    }
    s.resolve_attachments.push(AttachmentReference {
        attachment: 0,
        layout: ColorAttachmentOptimal,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use vkremote_wire::types::{AttachmentDescription, SubpassDescription};

    fn pass() -> CreateRenderPassParams {
        let dst = AttachmentDescription {
            flags: 0,
            format: Format::Other(91),
            samples: SampleCount::Count1,
            load_op: Default::default(),
            store_op: AttachmentStoreOp::Store,
            stencil_load_op: Default::default(),
            stencil_store_op: Default::default(),
            initial_layout: ShaderReadOnlyOptimal,
            final_layout: ShaderReadOnlyOptimal,
        };
        let z = AttachmentDescription {
            format: Format::D24UnormS8Uint,
            samples: SampleCount::Count4,
            initial_layout: DepthStencilAttachmentOptimal,
            final_layout: DepthStencilAttachmentOptimal,
            ..dst.clone()
        };
        let src = AttachmentDescription {
            samples: SampleCount::Count4,
            initial_layout: ColorAttachmentOptimal,
            final_layout: ColorAttachmentOptimal,
            ..dst.clone()
        };
        CreateRenderPassParams {
            attachments: vec![dst, z, src],
            subpasses: vec![SubpassDescription {
                flags: 0,
                pipeline_bind_point: PipelineBindPoint::Graphics,
                input_attachments: vec![],
                color_attachments: vec![AttachmentReference {
                    attachment: 2,
                    layout: ColorAttachmentOptimal,
                }],
                depth_stencil_attachment: Some(AttachmentReference {
                    attachment: 1,
                    layout: DepthStencilAttachmentOptimal,
                }),
                resolve_attachments: vec![],
                preserve_attachments: vec![],
            }],
            dependencies: vec![],
        }
    }

    #[test]
    fn exact_pass_only() {
        let mut p = pass();
        assert!(!restore(&mut p, 0, false));
        assert!(!restore(&mut p, 8, false));
        assert!(restore(&mut p, 4, false));
        assert_eq!(p.subpasses[0].resolve_attachments[0].attachment, 0);
        p.subpasses[0].resolve_attachments[0].attachment = AttachmentReference::UNUSED;
        let copy = p.clone();
        assert!(!restore(&mut p, 4, false));
        assert_eq!(p, copy);
    }

    #[test]
    fn compact_color_requires_explicit_msaa8_mode() {
        let mut p = pass();
        p.attachments[0].format = Format::B8G8R8A8Unorm;
        p.attachments[2].format = Format::B8G8R8A8Unorm;
        assert!(!restore(&mut p, 4, true));
        p.attachments[1].samples = SampleCount::from(8u32);
        p.attachments[2].samples = SampleCount::from(8u32);
        assert!(!restore(&mut p, 8, false));
        assert!(restore(&mut p, 8, true));
        assert_eq!(p.subpasses[0].resolve_attachments[0].attachment, 0);
        assert!(!restore(&mut p, 8, true));
    }

    #[test]
    fn unrelated_passes_are_unchanged() {
        let mut a = pass();
        a.attachments[0].format = Format::R8G8B8A8Srgb;
        let mut b = pass();
        b.subpasses[0].color_attachments[0].attachment = 0;
        let mut c = pass();
        c.subpasses[0].preserve_attachments.push(0);
        let mut d = pass();
        d.subpasses.push(d.subpasses[0].clone());
        let mut e = pass();
        e.attachments[0].samples = SampleCount::Count4;
        for mut p in [a, b, c, d, e] {
            let copy = p.clone();
            assert!(!restore(&mut p, 4, false));
            assert_eq!(p, copy);
        }
    }
}

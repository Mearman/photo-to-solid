//! Translates the WGSL text of a step into the language of a native interface, with the compiler that `wgpu` uses itself.

use core_contracts::component::BackendError;
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

use super::{Real, Step};

fn refused(step: Step, reason: &dyn std::fmt::Display) -> BackendError {
    BackendError::Pipeline(format!("{}: {reason}", step.name()))
}

fn parse(step: Step, text: &str) -> Result<(naga::Module, ModuleInfo), BackendError> {
    let module = naga::front::wgsl::parse_str(text);
    let module = module.map_err(|error| refused(step, &error.emit_to_string(text)))?;
    let allowed = Capabilities::SHADER_FLOAT16 | Capabilities::COOPERATIVE_MATRIX;
    let mut validator = Validator::new(ValidationFlags::all(), allowed);
    let checked = validator.validate(&module);
    let info = checked.map_err(|error| refused(step, &error.emit_to_string(text)))?;
    Ok((module, info))
}

/// The buffers that a step binds, in order: its parameters, two sources, and its target.
#[cfg(any(target_os = "macos", target_os = "ios"))]
const BINDINGS: [u8; 4] = [0, 1, 2, 3];

/// The step in the Metal Shading Language, with the name of its function and the threads of one of its groups, which Metal leaves to the caller.
///
/// # Errors
/// Returns [`BackendError::Pipeline`] with the compiler's message.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn metal(step: Step) -> Result<(String, String, [u32; 3]), BackendError> {
    use naga::back::msl;
    let (module, info) = parse(step, &step.wgsl(Real::Half))?;
    let mut resources = msl::EntryPointResources::default();
    for binding in BINDINGS {
        let place = naga::ResourceBinding {
            group: 0,
            binding: u32::from(binding),
        };
        let target = msl::BindTarget {
            buffer: Some(binding),
            mutable: binding == 3,
            ..Default::default()
        };
        resources.resources.insert(place, target);
    }
    let unchecked = naga::proc::BoundsCheckPolicy::Unchecked;
    let options = msl::Options {
        lang_version: (3, 0),
        per_entry_point_map: [("main".to_owned(), resources)].into_iter().collect(),
        bounds_check_policies: naga::proc::BoundsCheckPolicies {
            index: unchecked,
            buffer: unchecked,
            image_load: unchecked,
            binding_array: unchecked,
        },
        ..Default::default()
    };
    let pipeline = msl::PipelineOptions::default();
    let written = msl::write_string(&module, &info, &options, &pipeline);
    let (text, translation) = written.map_err(|error| refused(step, &error))?;
    let name = translation.entry_point_names.into_iter().next();
    let name = name.ok_or_else(|| refused(step, &"it has no entry point"))?;
    let name = name.map_err(|error| refused(step, &error))?;
    Ok((text, name, module.entry_points[0].workgroup_size))
}

/// The step in SPIR-V, whose function is called `main`.
///
/// # Errors
/// Returns [`BackendError::Pipeline`] with the compiler's message.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) fn spirv(step: Step) -> Result<Vec<u32>, BackendError> {
    write(step, &step.wgsl(Real::Half))
}

/// The matrix product on cooperative matrices with `side` rows and columns, each shared by the `lanes` threads of a subgroup.
///
/// # Errors
/// As for [`spirv`].
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) fn cooperative(side: u32, lanes: u32) -> Result<Vec<u32>, BackendError> {
    let text = super::text(Real::Half, &["multiply-cooperative"]);
    let text = text.replace("LANES", &lanes.to_string());
    let text = text.replace("SIDE", &side.to_string());
    write(
        Step::Multiply,
        &format!("enable wgpu_cooperative_matrix;\n{text}"),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn write(step: Step, text: &str) -> Result<Vec<u32>, BackendError> {
    use naga::back::spv;
    let (module, info) = parse(step, text)?;
    let options = spv::Options {
        lang_version: (1, 3),
        ..Default::default()
    };
    let pipeline = spv::PipelineOptions {
        shader_stage: naga::ShaderStage::Compute,
        entry_point: "main".to_owned(),
    };
    spv::write_vec(&module, &info, &options, Some(&pipeline)).map_err(|error| refused(step, &error))
}

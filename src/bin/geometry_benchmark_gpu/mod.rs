use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::geometry::implicit::{DistanceQuality, FieldProgram, FlatFieldProgram, Vec3};

const WORKGROUP_SIZE: u32 = 64;
const MAX_VALUE_STACK: usize = 16;
const MAX_TRANSFORM_STACK: usize = 8;
const VALUE_TOLERANCE: f32 = 2.0e-5;
const LIPSCHITZ_TOLERANCE: f32 = 2.0e-5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuQuery {
    position: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuFieldResult {
    value: f32,
    material_id: u32,
    lipschitz_bound: f32,
    distance_quality: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuParameters {
    instruction_count: u32,
    query_count: u32,
    reserved: [u32; 2],
}

#[derive(Clone, Copy, Debug)]
struct TimingStats {
    mean_ms: f64,
    median_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

#[derive(Clone, Copy, Debug)]
struct ParityStats {
    max_value_error: f32,
    max_lipschitz_error: f32,
    material_mismatches: usize,
    distance_quality_mismatches: usize,
    checksums_match: bool,
}

fn summarize_timings(timings: &[f64]) -> TimingStats {
    assert!(!timings.is_empty());
    let mut sorted = timings.to_vec();
    sorted.sort_by(|left, right| left.partial_cmp(right).unwrap());
    let middle = sorted.len() / 2;
    let median = if sorted.len() % 2 == 0 {
        (sorted[middle - 1] + sorted[middle]) * 0.5
    } else {
        sorted[middle]
    };
    let p95_rank = sorted.len().saturating_mul(95).div_ceil(100).max(1);
    TimingStats {
        mean_ms: sorted.iter().sum::<f64>() / sorted.len() as f64,
        median_ms: median,
        p95_ms: sorted[p95_rank - 1],
        max_ms: *sorted.last().unwrap(),
    }
}

fn json_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn distance_quality_code(quality: DistanceQuality) -> u32 {
    match quality {
        DistanceQuality::ExactSignedDistance => 0,
        DistanceQuality::ApproximateSignedDistance => 1,
    }
}

fn verify_gpu_results(
    field: &FieldProgram,
    points: &[Vec3],
    gpu_results: &[GpuFieldResult],
) -> ParityStats {
    assert_eq!(points.len(), gpu_results.len());

    let mut max_value_error = 0.0_f32;
    let mut max_lipschitz_error = 0.0_f32;
    let mut material_mismatches = 0usize;
    let mut distance_quality_mismatches = 0usize;
    let mut tree_checksum = 0.0_f64;
    let mut gpu_checksum = 0.0_f64;

    for (point, gpu) in points.iter().zip(gpu_results.iter()) {
        let tree = field
            .sample(*point)
            .expect("CPU tree query failed during GPU parity check");
        let value_error = (tree.value - gpu.value).abs();
        let lipschitz_error = (tree.lipschitz_bound - gpu.lipschitz_bound).abs();
        max_value_error = max_value_error.max(value_error);
        max_lipschitz_error = max_lipschitz_error.max(lipschitz_error);

        if tree.material_id != gpu.material_id {
            material_mismatches += 1;
        }
        if distance_quality_code(tree.distance_quality) != gpu.distance_quality {
            distance_quality_mismatches += 1;
        }

        tree_checksum += f64::from(tree.value)
            + f64::from(tree.material_id) * 0.0001
            + f64::from(tree.lipschitz_bound) * 0.01;
        gpu_checksum += f64::from(gpu.value)
            + f64::from(gpu.material_id) * 0.0001
            + f64::from(gpu.lipschitz_bound) * 0.01;
    }

    let checksums_match = max_value_error <= VALUE_TOLERANCE
        && max_lipschitz_error <= LIPSCHITZ_TOLERANCE
        && material_mismatches == 0
        && distance_quality_mismatches == 0
        && (tree_checksum - gpu_checksum).abs() <= 1.0e-5 * tree_checksum.abs().max(1.0);

    ParityStats {
        max_value_error,
        max_lipschitz_error,
        material_mismatches,
        distance_quality_mismatches,
        checksums_match,
    }
}

fn request_gpu() -> (wgpu::Adapter, wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter =
        async_std::task::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .expect("no Vulkan adapter is available for the field-query benchmark");

    let (device, queue) =
        async_std::task::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Implicit Field Query Benchmark Device"),
            required_features: wgpu::Features::default(),
            required_limits: wgpu::Limits {
                max_texture_dimension_1d: 4096,
                max_texture_dimension_2d: 4096,
                ..wgpu::Limits::default()
            },
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .expect("could not create a WGPU device for the field-query benchmark");

    (adapter, device, queue)
}

fn dispatch(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &wgpu::ComputePipeline,
    bind_group: &wgpu::BindGroup,
    workgroups: u32,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Implicit Field Query Encoder"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Implicit Field Query Pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(workgroups, 1, 1);
    }
    queue.submit(Some(encoder.finish()));
    let _ = device.poll(wgpu::PollType::wait());
}

fn readback_results(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    output: &wgpu::Buffer,
    staging: &wgpu::Buffer,
    byte_count: u64,
) -> Vec<GpuFieldResult> {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Implicit Field Result Readback Encoder"),
    });
    encoder.copy_buffer_to_buffer(output, 0, staging, 0, byte_count);
    queue.submit(Some(encoder.finish()));

    let slice = staging.slice(..);
    let (sender, receiver) = flume::bounded(1);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    let _ = device.poll(wgpu::PollType::wait());
    receiver
        .recv()
        .expect("GPU result readback callback was dropped")
        .expect("could not map the GPU result buffer");

    let mapped = slice.get_mapped_range();
    let results = bytemuck::cast_slice::<u8, GpuFieldResult>(&mapped).to_vec();
    drop(mapped);
    staging.unmap();
    results
}

/// Runs one field program over a fixed query set, then compares every output to
/// the recursive CPU tree. Timings include dispatch submission and device wait,
/// but exclude upload, pipeline creation, and result readback.
pub fn run_gpu_field_query_case(
    label: &str,
    field: &FieldProgram,
    points: &[Vec3],
    warmups: usize,
    measured: usize,
) -> String {
    assert!(!points.is_empty() && measured > 0);
    let compile_started = Instant::now();
    let flat = field.compile();
    let field_compile_ms = compile_started.elapsed().as_secs_f64() * 1000.0;
    supports_gpu_field_query(&flat).expect("field exceeds GPU interpreter stack limits");
    assert!(
        flat.max_value_stack_depth() <= MAX_VALUE_STACK,
        "field needs a value stack deeper than the GPU kernel supports"
    );
    assert!(
        flat.max_transform_depth() <= MAX_TRANSFORM_STACK,
        "field needs a transform stack deeper than the GPU kernel supports"
    );
    assert!(points.len() <= u32::MAX as usize);

    let pipeline_started = Instant::now();
    let (adapter, device, queue) = request_gpu();
    let adapter_info = adapter.get_info();
    let limits = device.limits();
    assert!(
        limits.max_compute_workgroup_size_x >= WORKGROUP_SIZE
            && limits.max_compute_invocations_per_workgroup >= WORKGROUP_SIZE,
        "adapter does not support the field query kernel's 64-thread workgroup"
    );

    let workgroups = (points.len() as u32).div_ceil(WORKGROUP_SIZE);
    assert!(
        workgroups <= limits.max_compute_workgroups_per_dimension,
        "query count exceeds this adapter's one-dimensional dispatch limit"
    );

    let instruction_bytes = flat.gpu_bytes();
    let queries: Vec<GpuQuery> = points
        .iter()
        .map(|point| GpuQuery {
            position: [point.x, point.y, point.z, 0.0],
        })
        .collect();

    let instruction_byte_count = instruction_bytes.len() as u64;
    let query_byte_count = (queries.len() * std::mem::size_of::<GpuQuery>()) as u64;
    let result_byte_count = (points.len() * std::mem::size_of::<GpuFieldResult>()) as u64;
    let max_storage_bytes = u64::from(limits.max_storage_buffer_binding_size);
    let max_buffer_bytes = limits.max_buffer_size;
    assert!(
        instruction_byte_count <= max_storage_bytes
            && query_byte_count <= max_storage_bytes
            && result_byte_count <= max_storage_bytes
            && instruction_byte_count <= max_buffer_bytes
            && query_byte_count <= max_buffer_bytes
            && result_byte_count <= max_buffer_bytes,
        "field-query buffers exceed the adapter's storage binding or buffer size"
    );

    let instruction_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Flat Field Instruction Buffer"),
        contents: instruction_bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let query_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Field Query Input Buffer"),
        contents: bytemuck::cast_slice(&queries),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Field Query Output Buffer"),
        size: result_byte_count,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Field Query Readback Buffer"),
        size: result_byte_count,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let parameters = GpuParameters {
        instruction_count: flat.instruction_count() as u32,
        query_count: points.len() as u32,
        reserved: [0; 2],
    };
    let parameter_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Field Query Parameters"),
        contents: bytemuck::cast_slice(&[parameters]),
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Implicit Field Query Compute Shader"),
        source: wgpu::ShaderSource::Wgsl(wesl_core::include_wesl!("field_query_shader").into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("Implicit Field Query Compute Pipeline"),
        layout: None,
        module: &shader_module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let layout = pipeline.get_bind_group_layout(0);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Implicit Field Query Bind Group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: instruction_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: query_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: parameter_buffer.as_entire_binding(),
            },
        ],
    });
    let pipeline_setup_ms = pipeline_started.elapsed().as_secs_f64() * 1000.0;

    for _ in 0..warmups {
        dispatch(&device, &queue, &pipeline, &bind_group, workgroups);
    }

    let mut timings = Vec::with_capacity(measured);
    for _ in 0..measured {
        let started = Instant::now();
        dispatch(&device, &queue, &pipeline, &bind_group, workgroups);
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
    }

    let gpu_results = readback_results(
        &device,
        &queue,
        &output_buffer,
        &staging_buffer,
        result_byte_count,
    );
    let parity = verify_gpu_results(field, points, &gpu_results);
    let timing = summarize_timings(&timings);
    let queries_per_second = points.len() as f64 * 1000.0 / timing.mean_ms;

    format!(
        concat!(
            "{{",
            "\"fixture\":\"{}\",",
            "\"adapter_name\":\"{}\",",
            "\"backend\":\"{:?}\",",
            "\"device_type\":\"{:?}\",",
            "\"driver\":\"{}\",",
            "\"query_count\":{},",
            "\"workgroup_size\":{},",
            "\"workgroups\":{},",
            "\"instruction_count\":{},",
            "\"instruction_record_bytes\":64,",
            "\"instruction_storage_bytes\":{},",
            "\"max_value_stack_depth\":{},",
            "\"max_transform_stack_depth\":{},",
            "\"field_compile_ms\":{:.6},",
            "\"pipeline_and_setup_ms\":{:.6},",
            "\"warmup_runs\":{},",
            "\"measured_runs\":{},",
            "\"dispatch_wait_ms\":{{\"mean\":{:.6},\"median\":{:.6},\"p95\":{:.6},\"max\":{:.6}}},",
            "\"queries_per_second\":{:.2},",
            "\"max_abs_value_error\":{:.9},",
            "\"max_abs_lipschitz_error\":{:.9},",
            "\"material_mismatches\":{},",
            "\"distance_quality_mismatches\":{},",
            "\"checksums_match\":{}",
            "}}"
        ),
        json_string(label),
        json_string(&adapter_info.name),
        adapter_info.backend,
        adapter_info.device_type,
        json_string(&adapter_info.driver),
        points.len(),
        WORKGROUP_SIZE,
        workgroups,
        flat.instruction_count(),
        flat.storage_bytes(),
        flat.max_value_stack_depth(),
        flat.max_transform_depth(),
        field_compile_ms,
        pipeline_setup_ms,
        warmups,
        measured,
        timing.mean_ms,
        timing.median_ms,
        timing.p95_ms,
        timing.max_ms,
        queries_per_second,
        parity.max_value_error,
        parity.max_lipschitz_error,
        parity.material_mismatches,
        parity.distance_quality_mismatches,
        parity.checksums_match,
    )
}

pub fn supports_gpu_field_query(flat: &FlatFieldProgram) -> Result<(), String> {
    if flat.max_value_stack_depth() > MAX_VALUE_STACK {
        return Err(format!(
            "field value stack depth {} exceeds GPU limit {}",
            flat.max_value_stack_depth(),
            MAX_VALUE_STACK
        ));
    }
    if flat.max_transform_depth() > MAX_TRANSFORM_STACK {
        return Err(format!(
            "field transform depth {} exceeds GPU limit {}",
            flat.max_transform_depth(),
            MAX_TRANSFORM_STACK
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{GpuFieldResult, GpuParameters, GpuQuery, distance_quality_code};
    use crate::geometry::implicit::DistanceQuality;

    const FIELD_QUERY_SHADER: &str = include_str!("../../graphics/field_query_shader.wesl");

    #[test]
    fn gpu_storage_records_match_wgsl_alignment_and_sizes() {
        assert_eq!(std::mem::size_of::<GpuQuery>(), 16);
        assert_eq!(std::mem::align_of::<GpuQuery>(), 4);
        assert_eq!(std::mem::size_of::<GpuFieldResult>(), 16);
        assert_eq!(std::mem::size_of::<GpuParameters>(), 16);
        assert_eq!(std::mem::align_of::<GpuParameters>(), 4);
    }

    #[test]
    fn gpu_kernel_has_the_expected_bindings_and_bounded_stacks() {
        assert!(FIELD_QUERY_SHADER.contains("@workgroup_size(64, 1, 1)"));
        assert!(FIELD_QUERY_SHADER.contains("@binding(0) var<storage, read> instructions"));
        assert!(FIELD_QUERY_SHADER.contains("@binding(1) var<storage, read> queries"));
        assert!(FIELD_QUERY_SHADER.contains("@binding(2) var<storage, read_write> results"));
        assert!(FIELD_QUERY_SHADER.contains("@binding(3) var<uniform> parameters"));
        assert!(FIELD_QUERY_SHADER.contains("MAX_VALUE_STACK: u32 = 16u"));
        assert!(FIELD_QUERY_SHADER.contains("array<FieldResult, MAX_VALUE_STACK>"));
        assert!(FIELD_QUERY_SHADER.contains("MAX_TRANSFORM_STACK: u32 = 8u"));
        assert!(FIELD_QUERY_SHADER.contains("array<vec3<f32>, MAX_TRANSFORM_STACK>"));
        assert!(FIELD_QUERY_SHADER.contains("if (query_index >= parameters.query_count)"));
    }

    #[test]
    fn distance_quality_codes_are_stable_for_the_gpu_contract() {
        assert_eq!(
            distance_quality_code(DistanceQuality::ExactSignedDistance),
            0
        );
        assert_eq!(
            distance_quality_code(DistanceQuality::ApproximateSignedDistance),
            1
        );
    }
}

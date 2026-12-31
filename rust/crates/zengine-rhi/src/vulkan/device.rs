//! Vulkan device initialization, resource creation, swapchain, and queue submission.

use super::*;

/// A Vulkan device on the best adapter, with one queue.
pub struct Device {
    pub(super) inner: Arc<Inner>,
    /// The adapter's name.
    pub name: String,
}

impl Device {
    /// The discrete (else integrated) adapter with Vulkan 1.3 and push descriptors, or the one [`ADAPTER_VAR`] names.
    /// `debug` turns on the validation layer of the Vulkan SDK, with its checks of synchronization; see
    /// [`Device::debug_messages`].
    pub fn new(debug: bool) -> Result<Device, String> {
        let allow_null = !std::env::var_os("ZENGINE_VULKAN_NO_NULL_DESC").is_some_and(|v| v == "1");
        Self::new_with_options(debug, None, allow_null)
    }

    /// Creates a Vulkan device with an explicit pipeline cache file path (None uses the default per-adapter cache in
    /// `program::cache_dir()`) and an option to disable `VK_EXT_robustness2::nullDescriptor` (for testing the fallback
    /// dummy descriptors).
    pub fn new_with_options(
        debug: bool,
        cache_path: Option<std::path::PathBuf>,
        allow_null_descriptor: bool,
    ) -> Result<Device, String> {
        // The loader filter is process-wide. A second opener must not observe our temporary
        // value, wait for the lock and then enumerate drivers after we removed it.
        let _driver = crate::driver::lock();
        // Dozen (Vulkan over D3D12) is the last resort, and listing it loads the D3D12 drivers of every adapter into
        // the process (about 40 MB here): the loader leaves it out unless nothing else works or the user chose.
        #[cfg(windows)]
        {
            const DISABLE: &str = "VK_LOADER_DRIVERS_DISABLE";
            if std::env::var_os(DISABLE).is_none() && std::env::var_os(ADAPTER_VAR).is_none() {
                // SAFETY: the process environment of Windows is locked by its own calls; the variable is the
                // loader's, read while the instance is made, and no other code of the engine reads it.
                unsafe { std::env::set_var(DISABLE, "*dzn*") };
                let opened = Device::open(debug, cache_path.clone(), allow_null_descriptor);
                // SAFETY: as above.
                unsafe { std::env::remove_var(DISABLE) };
                if opened.is_ok() {
                    return opened;
                }
            }
        }
        Device::open(debug, cache_path, allow_null_descriptor)
    }

    /// Whether the device uses `VK_EXT_robustness2::nullDescriptor` (false: dummy fallback descriptors are bound).
    pub fn has_null_descriptors(&self) -> bool {
        self.inner.fallbacks.is_none()
    }

    /// Saves the Vulkan driver pipeline cache to `path` and returns the number of bytes written.
    pub fn save_pipeline_cache(&self, path: &std::path::Path) -> Result<usize, String> {
        if self.inner.pipeline_cache == vk::PipelineCache::null() {
            return Err("Vulkan: no pipeline cache".into());
        }
        // SAFETY: device and pipeline_cache are alive for the lifetime of self.
        unsafe { save_vk_pipeline_cache(&self.inner.device, self.inner.pipeline_cache, path) }
    }

    pub(super) fn open(
        debug: bool,
        cache_path: Option<std::path::PathBuf>,
        allow_null_descriptor: bool,
    ) -> Result<Device, String> {
        // SAFETY: plain Vulkan calls; every description points at locals that outlive the call, and what is created
        // before a failure is destroyed.
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("Vulkan is not installed: {e}"))?;
            let version = check("version", entry.try_enumerate_instance_version())?.unwrap_or(vk::API_VERSION_1_0);
            if version < vk::API_VERSION_1_3 {
                return Err(format!("Vulkan 1.{} is installed (1.3 is needed)", vk::api_version_minor(version)));
            }
            let mut layers: Vec<*const c_char> = Vec::new();
            let mut extensions: Vec<*const c_char> = Vec::new();
            let available = check("instance extensions", entry.enumerate_instance_extension_properties(None))?;
            let surface_kinds: &[&CStr] = &[
                ash::khr::surface::NAME,
                #[cfg(windows)]
                ash::khr::win32_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::xlib_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::xcb_surface::NAME,
                #[cfg(all(unix, not(target_vendor = "apple")))]
                ash::khr::wayland_surface::NAME,
            ];
            for &name in surface_kinds {
                if available.iter().any(|e| e.extension_name_as_c_str() == Ok(name)) {
                    extensions.push(name.as_ptr());
                }
            }
            // The layer's checks of synchronization, with those of what shaders read and write (off by default):
            // through the layer's settings, or on older layers without the shaders' part.
            let on = [vk::TRUE];
            let setting = |name: &'static CStr| {
                let mut s = vk::LayerSettingEXT::default()
                    .layer_name(VALIDATION)
                    .setting_name(name)
                    .ty(vk::LayerSettingTypeEXT::BOOL32);
                // Not `values`: it takes bytes for the count.
                (s.value_count, s.p_values) = (1, on.as_ptr().cast());
                s
            };
            let settings = [setting(c"validate_sync"), setting(c"syncval_shader_accesses_heuristic")];
            let mut layer_settings = vk::LayerSettingsCreateInfoEXT::default();
            let checks = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
            let mut validation = vk::ValidationFeaturesEXT::default();
            let mut has_debug_utils = false;
            if debug {
                let found = check("layers", entry.enumerate_instance_layer_properties())?;
                if !found.iter().any(|l| l.layer_name_as_c_str() == Ok(VALIDATION)) {
                    return Err("Vulkan: no validation layer (the Vulkan SDK is not installed)".into());
                }
                layers.push(VALIDATION.as_ptr());
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
                has_debug_utils = true;
                let of_layer = entry.enumerate_instance_extension_properties(Some(VALIDATION)).unwrap_or_default();
                let has = |name: &CStr| of_layer.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
                if has(ash::ext::layer_settings::NAME) {
                    extensions.push(ash::ext::layer_settings::NAME.as_ptr());
                    layer_settings = layer_settings.settings(&settings);
                } else if has(ash::ext::validation_features::NAME) {
                    extensions.push(ash::ext::validation_features::NAME.as_ptr());
                    validation = validation.enabled_validation_features(&checks);
                }
            } else if available.iter().any(|e| e.extension_name_as_c_str() == Ok(ash::ext::debug_utils::NAME)) {
                extensions.push(ash::ext::debug_utils::NAME.as_ptr());
                has_debug_utils = true;
            }
            let app = vk::ApplicationInfo::default()
                .application_name(c"ZEngine")
                .engine_name(c"ZEngine")
                .api_version(vk::API_VERSION_1_3);
            let mut info = vk::InstanceCreateInfo::default()
                .application_info(&app)
                .enabled_layer_names(&layers)
                .enabled_extension_names(&extensions);
            if layer_settings.setting_count > 0 {
                info = info.push_next(&mut layer_settings);
            }
            if validation.enabled_validation_feature_count > 0 {
                info = info.push_next(&mut validation);
            }
            let instance = check("instance", entry.create_instance(&info, None))?;
            let messages: Box<Messages> = Box::default();
            let made = Device::with_instance(&entry, &instance, debug, allow_null_descriptor, &messages);
            let (debug, parts) = match made {
                Ok(m) => m,
                Err((debug, e)) => {
                    if let Some((d, messenger)) = debug {
                        d.destroy_debug_utils_messenger(messenger, None);
                    }
                    instance.destroy_instance(None);
                    return Err(e);
                }
            };
            let DeviceParts {
                adapter,
                device,
                limits,
                vendor_device,
                depth_stencil,
                timeline,
                compute_timeline,
                layouts,
                rays,
                multi_draw,
                dgc,
                null_descriptors,
                bindless_limit,
                compact_storage,
            } = parts;
            let bindless = if bindless_limit > 0 { Some(BindlessState::new(&device, bindless_limit)?) } else { None };
            let (constants_layout, samplers_layout, base_layout) = layouts;
            let memory = instance.get_physical_device_memory_properties(adapter.physical);
            let families = instance.get_physical_device_queue_family_properties(adapter.physical);
            let timestamps = families[adapter.family as usize].timestamp_valid_bits > 0;
            let pipeline_cache_path = Some(cache_path.unwrap_or_else(|| {
                crate::program::cache_dir()
                    .join(format!("vk_pipelines_{:04x}_{:04x}.bin", vendor_device.0, vendor_device.1))
            }));
            let initial_cache = pipeline_cache_path.as_ref().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
            let pipeline_cache = {
                let info = vk::PipelineCacheCreateInfo::default().initial_data(&initial_cache);
                device
                    .create_pipeline_cache(&info, None)
                    .or_else(|_| device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None))
                    .unwrap_or(vk::PipelineCache::null())
            };
            let allocator = Allocator::new(&memory, rays.is_some());
            let queue = device.get_device_queue(adapter.family, 0);
            let compute = adapter.compute_family.zip(compute_timeline).map(|(cf, ct)| ComputeQueue {
                family: cf,
                queue: Mutex::new(device.get_device_queue(cf, 0)),
                timeline: ct,
                signalled: AtomicU64::new(0),
                in_flight: Mutex::new(Vec::new()),
                recycled_lists: Mutex::new(Vec::new()),
            });
            let fallbacks = if null_descriptors {
                None
            } else {
                Some(Fallbacks::new(&device, &allocator, queue, adapter.family, adapter.compute_family)?)
            };
            let debug_labels = has_debug_utils.then(|| ash::ext::debug_utils::Device::new(&instance, &device));
            let inner = Inner {
                dgc: dgc.then(|| dgc::Generated::new(&instance, &device, adapter.physical)).flatten(),
                push: ash::khr::push_descriptor::Device::new(&instance, &device),
                accel: rays.map(|_| ash::khr::acceleration_structure::Device::new(&instance, &device)),
                accel_pool: accel::Pool::default(),
                scratch_align: rays.unwrap_or(1),
                surfaces: ash::khr::surface::Instance::new(&entry, &instance),
                swapchains: ash::khr::swapchain::Device::new(&instance, &device),
                queue: Mutex::new(queue),
                entry,
                instance,
                debug,
                debug_labels,
                messages,
                physical: adapter.physical,
                device,
                family: adapter.family,
                timeline,
                signalled: AtomicU64::new(0),
                in_flight: Mutex::new(Vec::new()),
                compute,
                recycled: Mutex::new(Recycled::default()),
                upload_chunks: AtomicU64::new(0),
                allocator,
                constants_layout,
                samplers_layout,
                base_layout,
                set_layouts: Mutex::default(),
                pipeline_layouts: Mutex::default(),
                bindless,
                compact_storage,
                samplers: Mutex::default(),
                next_id: AtomicU64::new(1),
                depth_stencil,
                max_anisotropy: limits.max_sampler_anisotropy,
                cb_range: (limits.max_uniform_buffer_range as u64).min(CB_RANGE),
                storage_align: limits.min_storage_buffer_offset_alignment.max(1),
                max_draws: if multi_draw { limits.max_draw_indirect_count.max(1) } else { 1 },
                timestamp_period: if timestamps { limits.timestamp_period } else { 0.0 },
                pipeline_cache,
                pipeline_cache_path,
                fallbacks,
                teardown: Default::default(),
            };
            Ok(Device { inner: Arc::new(inner), name: adapter.name })
        }
    }

    /// The messenger, the adapter and the device with what lives as long as it; on failure everything made here is
    /// destroyed, but the messenger, which goes back to be destroyed with the instance.
    ///
    /// # Safety
    /// `messages` must outlive the messenger.
    #[allow(clippy::type_complexity)]
    pub(super) unsafe fn with_instance(
        entry: &ash::Entry,
        instance: &ash::Instance,
        debug: bool,
        allow_null_descriptor: bool,
        messages: &Messages,
    ) -> Result<
        (Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>, DeviceParts),
        (Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>, String),
    > {
        // SAFETY: plain Vulkan calls on a live instance; descriptions point at locals alive for each call.
        unsafe {
            let mut messenger = None;
            if debug {
                let utils = ash::ext::debug_utils::Instance::new(entry, instance);
                let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                    .message_severity(
                        vk::DebugUtilsMessageSeverityFlagsEXT::WARNING | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
                    )
                    .message_type(vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION)
                    .pfn_user_callback(Some(debug_message))
                    .user_data(messages as *const Messages as *mut c_void);
                match utils.create_debug_utils_messenger(&info, None) {
                    Ok(m) => messenger = Some((utils, m)),
                    Err(e) => return Err((None, format!("Vulkan debug messenger: {e}"))),
                }
            }
            match Device::parts(instance, allow_null_descriptor) {
                Ok(parts) => Ok((messenger, parts)),
                Err(e) => Err((messenger, e)),
            }
        }
    }

    /// # Safety
    /// `instance` must be alive.
    pub(super) unsafe fn parts(instance: &ash::Instance, allow_null_descriptor: bool) -> Result<DeviceParts, String> {
        // SAFETY: plain Vulkan calls on a live instance; descriptions point at locals alive for each call.
        unsafe {
            let wanted = std::env::var(ADAPTER_VAR).ok().filter(|w| !w.is_empty());
            let mut reasons = Vec::new();
            let mut best: Option<Adapter> = None;
            for physical in check("adapters", instance.enumerate_physical_devices())? {
                match adapter(instance, physical) {
                    Ok(mut a) => {
                        if let Some(w) = &wanted {
                            if !a.name.to_lowercase().contains(&w.to_lowercase()) {
                                reasons.push(format!("{} is not the one {ADAPTER_VAR} names", a.name));
                                continue;
                            }
                            a.score += 10;
                        }
                        if best.as_ref().is_none_or(|b| a.score > b.score) {
                            best = Some(a);
                        }
                    }
                    Err(e) => reasons.push(e),
                }
            }
            let adapter = best.ok_or_else(|| {
                if reasons.is_empty() {
                    "Vulkan: no adapter".to_string()
                } else {
                    format!("Vulkan: no adapter runs the engine: {}", reasons.join("; "))
                }
            })?;
            let physical = adapter.physical;

            // Everything the device has, but the costly checks of every access and sparse memory.
            let mut v12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut structures = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
            let mut queries = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
            let mut generated = vk::PhysicalDeviceDeviceGeneratedCommandsFeaturesNV::default();
            let mut robust_have = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
            let mut have = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut v12)
                .push_next(&mut structures)
                .push_next(&mut generated)
                .push_next(&mut queries)
                .push_next(&mut robust_have);
            instance.get_physical_device_features2(physical, &mut have);
            let mut core = have.features;
            let multi_draw = core.multi_draw_indirect == vk::TRUE && core.draw_indirect_first_instance == vk::TRUE;
            // Ray queries in compute kernels: the structures, the queries and what both need.
            let found = instance.enumerate_device_extension_properties(physical).unwrap_or_default();
            let has_ext = |name: &CStr| found.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
            let dgc = multi_draw
                && has_ext(ash::nv::device_generated_commands::NAME)
                && generated.device_generated_commands == vk::TRUE
                && v12.buffer_device_address == vk::TRUE;
            let null_descriptors = allow_null_descriptor
                && has_ext(ash::ext::robustness2::NAME)
                && robust_have.null_descriptor == vk::TRUE;
            let ray_extensions = [
                ash::khr::acceleration_structure::NAME,
                ash::khr::ray_query::NAME,
                ash::khr::deferred_host_operations::NAME,
            ];
            let ray_queries = ray_extensions.iter().all(|name| has_ext(name))
                && structures.acceleration_structure == vk::TRUE
                && queries.ray_query == vk::TRUE
                && v12.buffer_device_address == vk::TRUE;
            core.robust_buffer_access = vk::FALSE;
            core.sparse_binding = vk::FALSE;
            core.sparse_residency_buffer = vk::FALSE;
            core.sparse_residency_image2_d = vk::FALSE;
            core.sparse_residency_image3_d = vk::FALSE;
            core.sparse_residency2_samples = vk::FALSE;
            core.sparse_residency4_samples = vk::FALSE;
            core.sparse_residency8_samples = vk::FALSE;
            core.sparse_residency16_samples = vk::FALSE;
            core.sparse_residency_aliased = vk::FALSE;
            let props = instance.get_physical_device_properties(physical);
            let limits = props.limits;
            let vendor_device = (props.vendor_id, props.device_id);
            let mut v12_props = vk::PhysicalDeviceVulkan12Properties::default();
            let mut scratch = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut v12_props);
            if ray_queries {
                properties = properties.push_next(&mut scratch);
            }
            instance.get_physical_device_properties2(physical, &mut properties);
            let bindless = v12.descriptor_indexing == vk::TRUE
                && v12.shader_sampled_image_array_non_uniform_indexing == vk::TRUE
                && v12.descriptor_binding_sampled_image_update_after_bind == vk::TRUE
                && v12.descriptor_binding_partially_bound == vk::TRUE
                && v12.runtime_descriptor_array == vk::TRUE
                && limits.max_bound_descriptor_sets >= 5
                && v12_props.max_descriptor_set_update_after_bind_sampled_images >= 1024
                && v12_props.max_per_stage_descriptor_update_after_bind_sampled_images >= 1024;
            let bindless_limit = if bindless {
                BINDLESS_SLOTS
                    .min(v12_props.max_descriptor_set_update_after_bind_sampled_images)
                    .min(v12_props.max_per_stage_descriptor_update_after_bind_sampled_images)
            } else {
                0
            };
            // DXC lays cbuffers out as D3D does (`-fvk-use-dx-layout`), which the scalar rules allow.
            let scalar = v12.scalar_block_layout == vk::TRUE;
            let mut on12 = vk::PhysicalDeviceVulkan12Features::default()
                .timeline_semaphore(true)
                .scalar_block_layout(scalar)
                .buffer_device_address(ray_queries || dgc)
                .descriptor_indexing(bindless)
                .shader_sampled_image_array_non_uniform_indexing(bindless)
                .descriptor_binding_sampled_image_update_after_bind(bindless)
                .descriptor_binding_partially_bound(bindless)
                .runtime_descriptor_array(bindless);
            let mut on_structures =
                vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default().acceleration_structure(true);
            let mut on_queries = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
            let mut on13 = vk::PhysicalDeviceVulkan13Features::default().dynamic_rendering(true);
            let mut robust = vk::PhysicalDeviceRobustness2FeaturesEXT::default().null_descriptor(true);
            let mut features =
                vk::PhysicalDeviceFeatures2::default().features(core).push_next(&mut on12).push_next(&mut on13);
            if null_descriptors {
                features = features.push_next(&mut robust);
            }
            if ray_queries {
                features = features.push_next(&mut on_structures).push_next(&mut on_queries);
            }
            let priorities = [1.0];
            let mut queues: SmallVec<[vk::DeviceQueueCreateInfo; 2]> = SmallVec::new();
            queues.push(
                vk::DeviceQueueCreateInfo::default().queue_family_index(adapter.family).queue_priorities(&priorities),
            );
            if let Some(cf) = adapter.compute_family {
                queues.push(vk::DeviceQueueCreateInfo::default().queue_family_index(cf).queue_priorities(&priorities));
            }
            let mut extensions = vec![ash::khr::swapchain::NAME.as_ptr(), ash::khr::push_descriptor::NAME.as_ptr()];
            let mut enable_generated =
                vk::PhysicalDeviceDeviceGeneratedCommandsFeaturesNV::default().device_generated_commands(true);
            if dgc {
                extensions.push(ash::nv::device_generated_commands::NAME.as_ptr());
                features = features.push_next(&mut enable_generated);
            }
            if null_descriptors {
                extensions.push(ash::ext::robustness2::NAME.as_ptr());
            }
            if ray_queries {
                extensions.extend(ray_extensions.iter().map(|name| name.as_ptr()));
            }
            let info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&extensions)
                .push_next(&mut features);
            let device = check("device", instance.create_device(physical, &info, None))?;
            let made = Device::globals(&device);
            let (timeline, layouts) = match made {
                Ok(g) => g,
                Err(e) => {
                    device.destroy_device(None);
                    return Err(e);
                }
            };
            let compute_timeline = if adapter.compute_family.is_some() {
                let mut kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
                let info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
                match check("compute fence", device.create_semaphore(&info, None)) {
                    Ok(sem) => Some(sem),
                    Err(e) => {
                        device.destroy_pipeline_layout(layouts.2, None);
                        device.destroy_descriptor_set_layout(layouts.1, None);
                        device.destroy_descriptor_set_layout(layouts.0, None);
                        device.destroy_semaphore(timeline, None);
                        device.destroy_device(None);
                        return Err(e);
                    }
                }
            } else {
                None
            };
            let d24 = instance.get_physical_device_format_properties(physical, vk::Format::D24_UNORM_S8_UINT);
            let depth_stencil =
                if d24.optimal_tiling_features.contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT) {
                    vk::Format::D24_UNORM_S8_UINT
                } else {
                    vk::Format::D32_SFLOAT_S8_UINT
                };
            let compact_formats = [
                vk::Format::R8_UNORM,
                vk::Format::R16_SFLOAT,
                vk::Format::R16G16_SFLOAT,
                vk::Format::B10G11R11_UFLOAT_PACK32,
            ];
            let compact_req = vk::FormatFeatureFlags::STORAGE_IMAGE
                | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR
                | vk::FormatFeatureFlags::COLOR_ATTACHMENT;
            let compact_storage = core.shader_storage_image_extended_formats == vk::TRUE
                && compact_formats.iter().all(|&f| {
                    instance
                        .get_physical_device_format_properties(physical, f)
                        .optimal_tiling_features
                        .contains(compact_req)
                });
            let scratch_align = (scratch.min_acceleration_structure_scratch_offset_alignment as u64).max(1);
            let rays = ray_queries.then_some(scratch_align);
            Ok(DeviceParts {
                adapter,
                device,
                limits,
                vendor_device,
                depth_stencil,
                timeline,
                compute_timeline,
                layouts,
                rays,
                multi_draw,
                dgc,
                null_descriptors,
                bindless_limit,
                compact_storage,
            })
        }
    }

    /// The fence and the layouts every pipeline shares.
    ///
    /// # Safety
    /// `device` must be alive.
    #[allow(clippy::type_complexity)]
    pub(super) unsafe fn globals(
        device: &ash::Device,
    ) -> Result<(vk::Semaphore, (vk::DescriptorSetLayout, vk::DescriptorSetLayout, vk::PipelineLayout)), String> {
        // SAFETY: plain creation calls; descriptions point at locals alive for each call. A failure leaves what was
        // made to the device's destruction, which the caller does next.
        unsafe {
            let mut kind = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            let info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
            let timeline = check("fence", device.create_semaphore(&info, None))?;
            let bindings = |ty, count: u32| -> Vec<vk::DescriptorSetLayoutBinding<'static>> {
                (0..count)
                    .map(|n| {
                        vk::DescriptorSetLayoutBinding::default()
                            .binding(n)
                            .descriptor_type(ty)
                            .descriptor_count(1)
                            .stage_flags(ALL_STAGES)
                    })
                    .collect()
            };
            let constants = bindings(vk::DescriptorType::UNIFORM_BUFFER, MAX_CB_SLOTS);
            let info = vk::DescriptorSetLayoutCreateInfo::default()
                .flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR)
                .bindings(&constants);
            let constants_layout = match device.create_descriptor_set_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan constants layout: {e}"));
                }
            };
            let samplers = bindings(vk::DescriptorType::SAMPLER, SAMPLER_SLOTS);
            let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&samplers);
            let samplers_layout = match device.create_descriptor_set_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_descriptor_set_layout(constants_layout, None);
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan samplers layout: {e}"));
                }
            };
            let sets = [constants_layout, samplers_layout];
            let info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
            let base_layout = match device.create_pipeline_layout(&info, None) {
                Ok(l) => l,
                Err(e) => {
                    device.destroy_descriptor_set_layout(samplers_layout, None);
                    device.destroy_descriptor_set_layout(constants_layout, None);
                    device.destroy_semaphore(timeline, None);
                    return Err(format!("Vulkan base layout: {e}"));
                }
            };
            Ok((timeline, (constants_layout, samplers_layout, base_layout)))
        }
    }

    /// A texture of `desc`, with the default view ([`TextureDesc::view_dimension`]).
    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let i = &self.inner;
        let mut desc = desc.clone();
        desc.width = desc.width.max(1);
        desc.height = if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) };
        desc.layers = desc.layers.max(1);
        desc.mips = desc.mips.max(1);
        let d3 = desc.dimension == Dimension::D3;
        // Every texture can be uploaded to, copied and read back.
        let mut usage = vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        for (has, flag) in [
            (Usage::SAMPLED, vk::ImageUsageFlags::SAMPLED),
            (Usage::RENDER_TARGET, vk::ImageUsageFlags::COLOR_ATTACHMENT),
            (Usage::DEPTH, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT),
            (Usage::STORAGE, vk::ImageUsageFlags::STORAGE),
        ] {
            if desc.usage.contains(has) {
                usage |= flag;
            }
        }
        let mut flags = vk::ImageCreateFlags::empty();
        if desc.other_format {
            // The twin may not allow every use of the format (storage of sRGB): views narrow the uses.
            flags |= vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
        }
        if desc.dimension == Dimension::D2 && desc.layers >= 6 && desc.width == desc.height {
            flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
        }
        if d3 && desc.usage.contains(Usage::RENDER_TARGET) {
            flags |= vk::ImageCreateFlags::TYPE_2D_ARRAY_COMPATIBLE;
        }
        let families = i.compute.as_ref().and_then(|c| {
            let share = desc.usage.contains(Usage::STORAGE)
                || (!desc.usage.contains(Usage::RENDER_TARGET) && !desc.usage.contains(Usage::DEPTH));
            share.then_some([i.family, c.family])
        });
        let mut info = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(match desc.dimension {
                Dimension::D1 => vk::ImageType::TYPE_1D,
                Dimension::D2 => vk::ImageType::TYPE_2D,
                Dimension::D3 => vk::ImageType::TYPE_3D,
            })
            .format(i.format(desc.format))
            .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: if d3 { desc.layers } else { 1 } })
            .mip_levels(desc.mips)
            .array_layers(if d3 { 1 } else { desc.layers })
            .samples(if desc.usage.contains(Usage::MSAA4) {
                vk::SampleCountFlags::TYPE_4
            } else {
                vk::SampleCountFlags::TYPE_1
            })
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        if let Some(fams) = &families {
            info = info.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(fams);
        } else {
            info = info.sharing_mode(vk::SharingMode::EXCLUSIVE);
        }
        // SAFETY: plain creation calls; on failure the image is destroyed before anything uses it.
        let (image, allocation) = unsafe {
            let image = check("texture", i.device.create_image(&info, None))?;
            let requirements = i.device.get_image_memory_requirements(image);
            let bound = i
                .allocator
                .alloc(&i.device, requirements, vk::MemoryPropertyFlags::DEVICE_LOCAL, false)
                .and_then(|a| match i.device.bind_image_memory(image, a.memory, a.offset) {
                    Ok(()) => Ok(a),
                    Err(e) => {
                        i.allocator.free(&i.device, &a);
                        Err(format!("Vulkan texture memory: {e}"))
                    }
                });
            match bound {
                Ok(a) => (image, a),
                Err(e) => {
                    i.device.destroy_image(image, None);
                    return Err(e);
                }
            }
        };
        self.wrap_texture(image, Some(allocation), usage, desc, State::Undefined)
    }

    pub(super) fn wrap_texture(
        &self,
        image: vk::Image,
        allocation: Option<Allocation>,
        usage: vk::ImageUsageFlags,
        desc: TextureDesc,
        state: State,
    ) -> Result<Texture, String> {
        let subresources = desc.mips * if desc.dimension == Dimension::D3 { 1 } else { desc.layers };
        let aspect = match desc.format {
            Format::Depth24Stencil8 | Format::Depth32FloatStencil8 => {
                vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
            }
            Format::Depth32Float => vk::ImageAspectFlags::DEPTH,
            _ => vk::ImageAspectFlags::COLOR,
        };
        let shared = Arc::new(TextureResource {
            kept: AtomicU64::new(0),
            inner: self.inner.clone(),
            image,
            allocation,
            usage,
            aspect,
            states: Mutex::new(vec![state; subresources as usize]),
            all_shader_read: AtomicBool::new(state == State::ShaderRead),
            acquire_wait: Mutex::new(None),
            desc,
        });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        let view = self.view(&shared, &full)?;
        Ok(Texture { view })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.inner.texture, desc)
    }

    pub(super) fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let i = &self.inner;
        let d = &tex.desc;
        let format = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let depth3 = d.dimension == Dimension::D3;
        assert!(depth3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let layers = if depth3 { 0..1 } else { layers };
        // What a view of `format` may be used for: an sRGB view of a texture with storage is not storage.
        let mut usage = tex.usage;
        if format.is_srgb() {
            usage &= !vk::ImageUsageFlags::STORAGE;
        }
        let make = |kind: vk::ImageViewType, aspect: vk::ImageAspectFlags, layers: Range<u32>| {
            let mut uses = vk::ImageViewUsageCreateInfo::default().usage(usage);
            let info = vk::ImageViewCreateInfo::default()
                .image(tex.image)
                .view_type(kind)
                .format(i.format(format))
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: aspect,
                    base_mip_level: mips.start,
                    level_count: mips.len() as u32,
                    base_array_layer: layers.start,
                    layer_count: layers.len() as u32,
                })
                .push_next(&mut uses);
            // SAFETY: a view of an image the view keeps; the description points at locals alive for the call.
            unsafe { check("texture view", i.device.create_image_view(&info, None)) }
        };
        let mut owned: Vec<(vk::ImageViewType, vk::ImageAspectFlags, vk::ImageView)> = Vec::new();
        let mut get = |kind: vk::ImageViewType, aspect: vk::ImageAspectFlags, layers: Range<u32>| {
            if let Some(&(_, _, view)) = owned.iter().find(|(k, a, _)| (*k, *a) == (kind, aspect)) {
                return Ok(view);
            }
            let view = make(kind, aspect, layers);
            if let Ok(view) = &view {
                owned.push((kind, aspect, *view));
            }
            view
        };
        // Shaders read depth alone; targets take every aspect.
        let read_aspect = if format.is_depth() { vk::ImageAspectFlags::DEPTH } else { tex.aspect };
        // Targets and storage of a cube are its faces as layers; a 3D target is its slices as layers.
        let (width, height) = d.mip_size(mips.start);
        let slices = if depth3 { (d.layers >> mips.start).max(1) } else { layers.len() as u32 };
        let layered = if depth3 {
            (vk::ImageViewType::TYPE_2D_ARRAY, 0..slices)
        } else if layers.len() == 1 && !matches!(v.dimension, ViewDimension::D2Array | ViewDimension::CubeArray) {
            (vk::ImageViewType::TYPE_2D, layers.clone())
        } else {
            (vk::ImageViewType::TYPE_2D_ARRAY, layers.clone())
        };
        let made = (|| {
            let sampled = if d.usage.contains(Usage::SAMPLED) {
                get(view_type(v.dimension), read_aspect, layers.clone())?
            } else {
                vk::ImageView::null()
            };
            let one_mip = mips.len() == 1;
            let target = if one_mip && (d.usage.contains(Usage::RENDER_TARGET) || d.usage.contains(Usage::DEPTH)) {
                get(layered.0, tex.aspect, layered.1.clone())?
            } else {
                vk::ImageView::null()
            };
            let storage = if one_mip && usage.contains(vk::ImageUsageFlags::STORAGE) {
                if matches!(v.dimension, ViewDimension::Cube | ViewDimension::CubeArray) {
                    get(vk::ImageViewType::TYPE_2D_ARRAY, tex.aspect, layers.clone())?
                } else {
                    get(view_type(v.dimension), tex.aspect, layers.clone())?
                }
            } else {
                vk::ImageView::null()
            };
            Ok::<_, String>((sampled, target, storage))
        })();
        let owned: Vec<vk::ImageView> = owned.into_iter().map(|(_, _, view)| view).collect();
        let (sampled, target, storage) = match made {
            Ok(m) => m,
            Err(e) => {
                for view in owned {
                    // SAFETY: nothing uses the views made before the failure.
                    unsafe { i.device.destroy_image_view(view, None) };
                }
                return Err(e);
            }
        };
        Ok(View {
            inner: Arc::new(ViewInner {
                kept: AtomicU64::new(0),
                texture: tex.clone(),
                id: i.id(),
                sampled,
                target,
                storage,
                bindless_slot: AtomicU32::new(u32::MAX),
                owned,
                mips,
                layers,
                target_layers: slices,
            }),
            width,
            height,
        })
    }

    /// An RGBA8 texture to draw into and sample.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    /// The sampler of `desc` (made once).
    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let i = &self.inner;
        let mut state = i.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let mip = match desc.mip {
            Filter::Nearest => vk::SamplerMipmapMode::NEAREST,
            Filter::Linear => vk::SamplerMipmapMode::LINEAR,
        };
        let white = desc.address.contains(&Address::BorderWhite);
        let anisotropy = (desc.anisotropy as f32).min(i.max_anisotropy);
        let info = vk::SamplerCreateInfo::default()
            .min_filter(filter(desc.min))
            .mag_filter(filter(desc.mag))
            .mipmap_mode(mip)
            .address_mode_u(address(desc.address[0]))
            .address_mode_v(address(desc.address[1]))
            .address_mode_w(address(desc.address[2]))
            .anisotropy_enable(anisotropy > 1.0)
            .max_anisotropy(anisotropy.max(1.0))
            .compare_enable(desc.compare.is_some())
            .compare_op(compare(desc.compare.unwrap_or(Compare::Never)))
            .mip_lod_bias(desc.mip_lod_bias_milli as f32 / 1000.0)
            .min_lod(0.0)
            .max_lod(vk::LOD_CLAMP_NONE)
            .border_color(if white {
                vk::BorderColor::FLOAT_OPAQUE_WHITE
            } else {
                vk::BorderColor::FLOAT_TRANSPARENT_BLACK
            });
        // SAFETY: plain creation call; samplers live as long as the device.
        let sampler = unsafe { check("sampler", i.device.create_sampler(&info, None))? };
        let id = state.samplers.len() as u32;
        state.samplers.push(sampler);
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// A swap chain showing frames in `window`, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let i = &self.inner;
        let surface = surface(i, window)?;
        // SAFETY: plain queries and creation calls; what is made before a failure is destroyed.
        unsafe {
            // From here the chain's drop destroys what it holds.
            let mut s = Swapchain {
                inner: i.clone(),
                surface,
                chain: vk::SwapchainKHR::null(),
                buffers: Vec::new(),
                current: 0,
                vsync: true,
                wanted: None,
                acquire_sems: Vec::new(),
                acquire_cursor: 0,
                ready: Vec::new(),
            };
            if !check("surface support", i.surfaces.get_physical_device_surface_support(i.physical, i.family, surface))?
            {
                return Err("Vulkan: the adapter cannot present to the window".into());
            }
            self.build_swapchain(&mut s, window.width(), window.height())?;
            Ok(s)
        }
    }

    /// (Re)creates the chain's buffers at the surface's size (`width` x `height` where the surface has none of its
    /// own) and takes the first one to draw into. Waits for the GPU.
    pub(super) fn build_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        let i = &self.inner;
        drain_pending_acquire(i, &s.buffers);
        // Nothing may refer to the old buffers, the submitted lists' included.
        self.wait_idle()?;
        s.buffers.clear();
        // SAFETY: plain queries and creation calls; the old chain is retired by the new one and destroyed once the
        // queue is done presenting from it.
        unsafe {
            check("queue wait", i.device.queue_wait_idle(*i.queue.lock().unwrap_or_else(|e| e.into_inner())))?;
            for semaphore in s.ready.drain(..) {
                i.device.destroy_semaphore(semaphore, None);
            }
            for (semaphore, _) in s.acquire_sems.drain(..) {
                i.device.destroy_semaphore(semaphore, None);
            }
            s.acquire_cursor = 0;
            let caps = check(
                "surface capabilities",
                i.surfaces.get_physical_device_surface_capabilities(i.physical, s.surface),
            )?;
            let formats =
                check("surface formats", i.surfaces.get_physical_device_surface_formats(i.physical, s.surface))?;
            let modes =
                check("present modes", i.surfaces.get_physical_device_surface_present_modes(i.physical, s.surface))?;
            let (format, vk_format) =
                [(Format::Rgba8Unorm, vk::Format::R8G8B8A8_UNORM), (Format::Bgra8Unorm, vk::Format::B8G8R8A8_UNORM)]
                    .into_iter()
                    .find(|(_, f)| formats.iter().any(|s| s.format == *f))
                    .ok_or("Vulkan: the window takes neither RGBA8 nor BGRA8")?;
            let color_space = formats.iter().find(|s| s.format == vk_format).expect("the format").color_space;
            let extent = if caps.current_extent.width == u32::MAX {
                vk::Extent2D {
                    width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width.max(1)),
                    height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height.max(1)),
                }
            } else {
                caps.current_extent
            };
            if extent.width == 0 || extent.height == 0 {
                return Err("Vulkan: the window has no area".into());
            }
            let mut count = caps.min_image_count.max(2);
            if caps.max_image_count > 0 {
                count = count.min(caps.max_image_count);
            }
            // Drawn into, read back by tests and screenshots.
            let wanted = vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            let usage = wanted & caps.supported_usage_flags;
            let mode = if s.vsync {
                vk::PresentModeKHR::FIFO
            } else {
                [vk::PresentModeKHR::IMMEDIATE, vk::PresentModeKHR::MAILBOX]
                    .into_iter()
                    .find(|m| modes.contains(m))
                    .unwrap_or(vk::PresentModeKHR::FIFO)
            };
            let alpha = [vk::CompositeAlphaFlagsKHR::OPAQUE, vk::CompositeAlphaFlagsKHR::INHERIT]
                .into_iter()
                .find(|a| caps.supported_composite_alpha.contains(*a))
                .unwrap_or(vk::CompositeAlphaFlagsKHR::OPAQUE);
            let info = vk::SwapchainCreateInfoKHR::default()
                .surface(s.surface)
                .min_image_count(count)
                .image_format(vk_format)
                .image_color_space(color_space)
                .image_extent(extent)
                .image_array_layers(1)
                .image_usage(usage)
                .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                .pre_transform(caps.current_transform)
                .composite_alpha(alpha)
                .present_mode(mode)
                .clipped(true)
                .old_swapchain(s.chain);
            let chain = check("swap chain", i.swapchains.create_swapchain(&info, None));
            if s.chain != vk::SwapchainKHR::null() {
                i.swapchains.destroy_swapchain(s.chain, None);
                s.chain = vk::SwapchainKHR::null();
            }
            s.chain = chain?;
            let images = check("back buffers", i.swapchains.get_swapchain_images(s.chain))?;
            s.buffers = images
                .into_iter()
                .map(|image| {
                    let desc = TextureDesc::d2(extent.width, extent.height, format, Usage::RENDER_TARGET);
                    self.wrap_texture(image, None, usage, desc, State::Undefined)
                })
                .collect::<Result<_, _>>()?;
            for _ in 0..s.buffers.len() {
                let made = i.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
                s.ready.push(check("semaphore", made)?);
            }
            // Pool N+2 binary acquire semaphores rotated per acquire so GPU waits via vkQueueSubmit instead of
            // CPU vkWaitForFences (backlog G-13.2).
            for _ in 0..s.buffers.len() + 2 {
                let made = i.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
                s.acquire_sems.push((check("acquire semaphore", made)?, Arc::new(AtomicU64::new(0))));
            }
            self.acquire(s)
        }
    }

    /// Takes the next buffer of the chain to draw into without blocking the CPU: the binary acquire semaphore is
    /// attached to the acquired back buffer and waited on by the first queue submit that touches it (backlog G-13.2).
    pub(super) fn acquire(&self, s: &mut Swapchain) -> Result<(), String> {
        let i = &self.inner;
        let slot = s.acquire_cursor;
        s.acquire_cursor = (slot + 1) % s.acquire_sems.len();
        let (sem, fence_cell) = (s.acquire_sems[slot].0, s.acquire_sems[slot].1.clone());
        let prev_fence = fence_cell.load(Ordering::Acquire);
        if prev_fence != 0 {
            i.wait(prev_fence)?;
            fence_cell.store(0, Ordering::Release);
        }
        // SAFETY: the chain and semaphore are alive and the semaphore's last consuming submit has completed.
        unsafe {
            let (index, _suboptimal) = check(
                "acquiring a back buffer",
                i.swapchains.acquire_next_image(s.chain, u64::MAX, sem, vk::Fence::null()),
            )?;
            s.current = index;
            *s.buffers[index as usize].view.inner.texture.acquire_wait.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((sem, fence_cell));
        }
        Ok(())
    }

    /// Ends a frame: `list` (usually empty by now) moves the back buffer to the present state and is submitted, then
    /// the chain shows the buffer, at the next vertical blank with `vsync`, and the next buffer is taken. A window
    /// whose size changed gets buffers of the new size.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, vsync: bool) -> Result<u64, String> {
        let i = &self.inner;
        list.transition(s.back_buffer(), State::Present);
        let ready = s.ready[s.current as usize];
        let value = self.submit_signalling(list, Some(ready))?;
        let (waits, chains, indices) = ([ready], [s.chain], [s.current]);
        let info = vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&chains).image_indices(&indices);
        // SAFETY: the queue has the commands that leave the buffer in the present state and signal `ready`.
        let shown = unsafe { i.swapchains.queue_present(*i.queue.lock().unwrap_or_else(|e| e.into_inner()), &info) };
        let stale = match shown {
            Ok(suboptimal) => suboptimal,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => true,
            Err(e) => return Err(format!("Vulkan present: {e}")),
        };
        let (w, h) = s.size();
        let resized = s.wanted.take().is_some();
        if stale || resized || vsync != s.vsync {
            s.vsync = vsync;
            self.build_swapchain(s, w, h)?;
        } else if let Err(e) = self.acquire(s) {
            self.build_swapchain(s, w, h).map_err(|_| e)?;
        }
        Ok(value)
    }

    /// Gives the chain's buffers a new size (the window's, after it was resized) at the end of the next
    /// [`Device::present`]. Not now: a buffer is taken at this point, and NVIDIA's driver on Wayland crashed when a
    /// chain was replaced with a buffer taken and never shown.
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.wanted = Some((width.max(1), height.max(1)));
        Ok(())
    }

    /// Bytes of GPU memory the device's buffers and textures take, as blocks taken from Vulkan.
    pub fn memory_used(&self) -> u64 {
        self.inner.allocator.device_local()
    }

    /// Total device-local VRAM heap capacity in bytes (approximation of budget when `VK_EXT_memory_budget` is absent).
    pub fn vram_budget(&self) -> u64 {
        // SAFETY: plain physical-device query.
        let props = unsafe { self.inner.instance.get_physical_device_memory_properties(self.inner.physical) };
        let mut total = 0u64;
        for heap in props.memory_heaps.iter().take(props.memory_heap_count as usize) {
            if heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                total = total.saturating_add(heap.size);
            }
        }
        total
    }

    /// `count` timestamp queries for lists to write ([`CommandList::write_timestamp`]).
    pub fn create_timestamps(&self, count: u32) -> Result<TimestampHeap, String> {
        let i = &self.inner;
        if i.timestamp_period == 0.0 {
            return Err("Vulkan: the queue has no timestamps".into());
        }
        let info = vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(count);
        // SAFETY: plain creation call.
        let pool = unsafe { check("timestamp queries", i.device.create_query_pool(&info, None))? };
        Ok(TimestampHeap { inner: Arc::new(TimestampInner { kept: AtomicU64::new(0), inner: i.clone(), pool }) })
    }

    /// Ticks per second of the timestamps of the queue.
    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        match self.inner.timestamp_period {
            0.0 => Err("Vulkan: the queue has no timestamps".into()),
            period => Ok((1e9 / period as f64).round() as u64),
        }
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] in memory the CPU reads back
    /// ([`Device::read_buffer`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let host = usage.contains(BufferUsage::MAP_READ);
        use vk::BufferUsageFlags as U;
        // Uses cost nothing to allow, and constants and copies are not named by `BufferUsage`.
        let all = U::TRANSFER_SRC
            | U::TRANSFER_DST
            | U::UNIFORM_BUFFER
            | U::STORAGE_BUFFER
            | U::VERTEX_BUFFER
            | U::INDEX_BUFFER
            | U::INDIRECT_BUFFER;
        let flags = if host { U::TRANSFER_SRC | U::TRANSFER_DST } else { all };
        let (buffer, allocation) = self.inner.buffer(size, flags, host)?;
        Ok(Buffer {
            inner: Arc::new(BufferInner {
                kept: AtomicU64::new(0),
                inner: self.inner.clone(),
                buffer,
                allocation,
                id: self.inner.id(),
                state: AtomicU8::new(BufferState::Fresh as u8),
            }),
            size,
            usage,
        })
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_buffer_now(b)
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing ([`Device::reached`] the value of
    /// the list that wrote it), without waiting.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.read_start(b, b.size)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing (after [`Device::wait`]
    /// on the submitting list's fence), without waiting for the entire queue to drain.
    pub fn read_buffer_start_now(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.read_start(b, len)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_start(b, len)
    }

    pub(super) fn read_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        assert!(b.usage.contains(BufferUsage::MAP_READ), "reading back a buffer without MAP_READ");
        let len = len.min(b.size) as usize;
        // SAFETY: the buffer's memory is mapped for as long as it lives, and the caller made sure the GPU is done
        // writing it.
        Ok(unsafe { std::slice::from_raw_parts(b.inner.allocation.mapped, len) }.to_vec())
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let reused = i.recycled.lock().unwrap_or_else(|e| e.into_inner()).lists.pop();
        // SAFETY: plain creation calls; a reused pool was reset when the GPU was done with it.
        unsafe {
            let (pool, buffer) = match reused {
                Some(pair) => pair,
                None => {
                    let info = vk::CommandPoolCreateInfo::default().queue_family_index(i.family);
                    let pool = check("command pool", i.device.create_command_pool(&info, None))?;
                    let info = vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1);
                    match i.device.allocate_command_buffers(&info) {
                        Ok(b) => (pool, b[0]),
                        Err(e) => {
                            i.device.destroy_command_pool(pool, None);
                            return Err(format!("Vulkan command buffer: {e}"));
                        }
                    }
                }
            };
            let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            if let Err(e) = i.device.begin_command_buffer(buffer, &begin) {
                i.device.destroy_command_pool(pool, None);
                return Err(format!("Vulkan command buffer: {e}"));
            }
            // Pipelines leave the reference to the list.
            i.device.cmd_set_stencil_reference(buffer, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
            Ok(CommandList {
                use_dgc: false,
                inner: i.clone(),
                id: i.id(),
                pool,
                buffer,
                uploads: Vec::new(),
                descriptors: Vec::new(),
                keep: Vec::new(),
                pipelines: [None, None],
                compute: false,
                compute_queue: false,
                wait_compute_value: 0,
                targets: None,
                rendering: false,
                binds: [Binds::default(), Binds::default()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                last_vertex: [None; 8],
                last_index: None,
                last_stencil: 0,
                constants: [([vk::DescriptorBufferInfo::default(); MAX_CB_SLOTS as usize], 0); 2],
                pending_img_barriers: Vec::new(),
                pending_buf_barriers: Vec::new(),
                pending_mem_barriers: Vec::new(),
                pending_src_stages: vk::PipelineStageFlags::empty(),
                pending_dst_stages: vk::PipelineStageFlags::empty(),
                pending_img_keys: SmallVec::new(),
                pending_buf_keys: SmallVec::new(),
                wait_semaphores: SmallVec::new(),
                storage: [false; 2],
                uav_dirty_bufs: SmallVec::new(),
                uav_dirty_imgs: SmallVec::new(),
                error: None,
            })
        }
    }

    /// A dedicated compute-queue command list for [`Device::submit_compute`]; falls back to a direct list if unavailable.
    pub fn compute_command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let Some(cq) = &i.compute else {
            return self.command_list();
        };
        let reused = cq.recycled_lists.lock().unwrap_or_else(|e| e.into_inner()).pop();
        // SAFETY: plain creation calls on the dedicated compute queue family; compute buffers never set graphics state.
        unsafe {
            let (pool, buffer) = match reused {
                Some(pair) => pair,
                None => {
                    let info = vk::CommandPoolCreateInfo::default().queue_family_index(cq.family);
                    let pool = check("compute command pool", i.device.create_command_pool(&info, None))?;
                    let info = vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1);
                    match i.device.allocate_command_buffers(&info) {
                        Ok(b) => (pool, b[0]),
                        Err(e) => {
                            i.device.destroy_command_pool(pool, None);
                            return Err(format!("Vulkan compute command buffer: {e}"));
                        }
                    }
                }
            };
            let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            if let Err(e) = i.device.begin_command_buffer(buffer, &begin) {
                i.device.destroy_command_pool(pool, None);
                return Err(format!("Vulkan compute command buffer: {e}"));
            }
            Ok(CommandList {
                use_dgc: false,
                inner: i.clone(),
                id: i.id(),
                pool,
                buffer,
                uploads: Vec::new(),
                descriptors: Vec::new(),
                keep: Vec::new(),
                pipelines: [None, None],
                compute: true,
                compute_queue: true,
                wait_compute_value: 0,
                targets: None,
                rendering: false,
                binds: [Binds::default(), Binds::default()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                last_vertex: [None; 8],
                last_index: None,
                last_stencil: 0,
                constants: [([vk::DescriptorBufferInfo::default(); MAX_CB_SLOTS as usize], 0); 2],
                pending_img_barriers: Vec::new(),
                pending_buf_barriers: Vec::new(),
                pending_mem_barriers: Vec::new(),
                pending_src_stages: vk::PipelineStageFlags::empty(),
                pending_dst_stages: vk::PipelineStageFlags::empty(),
                pending_img_keys: SmallVec::new(),
                pending_buf_keys: SmallVec::new(),
                wait_semaphores: SmallVec::new(),
                storage: [false; 2],
                uav_dirty_bufs: SmallVec::new(),
                uav_dirty_imgs: SmallVec::new(),
                error: None,
            })
        }
    }

    /// Closes `list` and queues it on the dedicated async compute queue, optionally waiting on direct-queue timeline `wait_direct`.
    pub fn submit_compute(&self, mut list: CommandList, wait_direct: Option<u64>) -> Result<u64, String> {
        let i = &self.inner;
        let Some(cq) = &i.compute else {
            return self.submit(list);
        };
        if !list.compute_queue {
            return self.submit(list);
        }
        i.retire_compute();
        i.retire();
        list.flush_barriers();
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        // SAFETY: resources stay alive in `cq.in_flight` until `cq.timeline` reaches `value`.
        unsafe {
            check("closing a compute command list", i.device.end_command_buffer(list.buffer))?;
            let queue = cq.queue.lock().unwrap_or_else(|e| e.into_inner());
            let value = cq.signalled.load(Ordering::SeqCst) + 1;
            let buffers = [list.buffer];
            let signals = [cq.timeline];
            let signal_values = [value];
            let mut wait_sems: SmallVec<[vk::Semaphore; 1]> = SmallVec::new();
            let mut wait_stages: SmallVec<[vk::PipelineStageFlags; 1]> = SmallVec::new();
            let mut wait_values: SmallVec<[u64; 1]> = SmallVec::new();
            if let Some(dval) = wait_direct.filter(|&v| v > 0) {
                wait_sems.push(i.timeline);
                wait_stages.push(vk::PipelineStageFlags::ALL_COMMANDS);
                wait_values.push(dval);
            }
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                .wait_semaphore_values(&wait_values)
                .signal_semaphore_values(&signal_values);
            let mut info = vk::SubmitInfo::default()
                .command_buffers(&buffers)
                .signal_semaphores(&signals)
                .push_next(&mut timeline);
            if !wait_sems.is_empty() {
                info = info.wait_semaphores(&wait_sems).wait_dst_stage_mask(&wait_stages);
            }
            check("compute submit", i.device.queue_submit(*queue, &[info], vk::Fence::null()))?;
            cq.signalled.store(value, Ordering::SeqCst);
            let submitted = Submitted {
                pool: std::mem::replace(&mut list.pool, vk::CommandPool::null()),
                buffer: list.buffer,
                uploads: std::mem::take(&mut list.uploads),
                descriptors: std::mem::take(&mut list.descriptors),
                _keep: std::mem::take(&mut list.keep),
            };
            let ahead = {
                let mut in_flight = cq.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                in_flight.push((value, submitted));
                in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
            };
            drop(queue);
            if let Some(oldest) = ahead {
                i.wait_compute(oldest)?;
            }
            Ok(value)
        }
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it. An error of
    /// the list's draws (a register holding what its pipeline does not take) comes out here.
    pub fn submit(&self, list: CommandList) -> Result<u64, String> {
        debug_assert!(!list.compute_queue, "submit a compute_command_list via submit_compute");
        self.submit_signalling(list, None)
    }

    /// Closes and submits `lists` in order in a single `vkQueueSubmit` + timeline signal (backlog G-12.2).
    pub fn submit_many(&self, mut lists: Vec<CommandList>) -> Result<u64, String> {
        if lists.is_empty() {
            return Ok(self.last_submitted_fence());
        }
        if lists.len() == 1 {
            return self.submit(lists.pop().expect("one list"));
        }
        let i = &self.inner;
        i.retire();
        let mut buffers: SmallVec<[vk::CommandBuffer; 8]> = SmallVec::with_capacity(lists.len());
        let mut wait_sems: SmallVec<[vk::Semaphore; 4]> = SmallVec::new();
        let mut wait_stages: SmallVec<[vk::PipelineStageFlags; 4]> = SmallVec::new();
        let mut wait_values: SmallVec<[u64; 4]> = SmallVec::new();
        let mut max_compute_wait = 0u64;
        for list in &mut lists {
            list.flush_barriers();
            list.end_rendering();
            if let Some(e) = list.error.take() {
                return Err(e);
            }
            max_compute_wait = max_compute_wait.max(list.wait_compute_value);
            for (sem, stage, _) in &list.wait_semaphores {
                wait_sems.push(*sem);
                wait_stages.push(*stage);
                wait_values.push(0);
            }
            buffers.push(list.buffer);
        }
        if max_compute_wait > 0
            && let Some(cq) = &i.compute
        {
            wait_sems.push(cq.timeline);
            wait_stages.push(vk::PipelineStageFlags::ALL_COMMANDS);
            wait_values.push(max_compute_wait);
        }
        // SAFETY: each list's resources stay alive in `in_flight` until the timeline semaphore reaches `value`.
        unsafe {
            for list in &lists {
                check("closing a command list", i.device.end_command_buffer(list.buffer))?;
            }
            let queue = i.queue.lock().unwrap_or_else(|e| e.into_inner());
            let value = i.signalled.load(Ordering::SeqCst) + 1;
            let signals = [i.timeline];
            let signal_values = [value];
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                .wait_semaphore_values(&wait_values)
                .signal_semaphore_values(&signal_values);
            let mut info = vk::SubmitInfo::default()
                .command_buffers(&buffers)
                .signal_semaphores(&signals)
                .push_next(&mut timeline);
            if !wait_sems.is_empty() {
                info = info.wait_semaphores(&wait_sems).wait_dst_stage_mask(&wait_stages);
            }
            check("submit", i.device.queue_submit(*queue, &[info], vk::Fence::null()))?;
            i.signalled.store(value, Ordering::SeqCst);
            let ahead = {
                let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                for mut list in lists {
                    for (_, _, fence_cell) in list.wait_semaphores.drain(..) {
                        fence_cell.store(value, Ordering::Release);
                    }
                    in_flight.push((
                        value,
                        Submitted {
                            pool: std::mem::replace(&mut list.pool, vk::CommandPool::null()),
                            buffer: list.buffer,
                            uploads: std::mem::take(&mut list.uploads),
                            descriptors: std::mem::take(&mut list.descriptors),
                            _keep: std::mem::take(&mut list.keep),
                        },
                    ));
                }
                in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
            };
            drop(queue);
            if let Some(oldest) = ahead {
                i.wait(oldest)?;
            }
            Ok(value)
        }
    }

    /// [`Device::submit`], also signalling `ready` (a swap chain's) when the list is done.
    pub(super) fn submit_signalling(&self, mut list: CommandList, ready: Option<vk::Semaphore>) -> Result<u64, String> {
        let i = &self.inner;
        i.retire();
        list.flush_barriers();
        list.end_rendering();
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        // SAFETY: what the list uses stays alive in `in_flight` until the fence reaches the value it signals.
        unsafe {
            check("closing a command list", i.device.end_command_buffer(list.buffer))?;
            let queue = i.queue.lock().unwrap_or_else(|e| e.into_inner());
            let value = i.signalled.load(Ordering::SeqCst) + 1;
            let buffers = [list.buffer];
            let (signals_arr, signal_len) = match ready {
                Some(r) => ([i.timeline, r], 2),
                None => ([i.timeline, vk::Semaphore::null()], 1),
            };
            // A value per semaphore; a binary one ignores its.
            let signal_values = [value, 0];
            let wait_len = list.wait_semaphores.len();
            let mut wait_sems: SmallVec<[vk::Semaphore; 4]> = SmallVec::with_capacity(wait_len + 1);
            let mut wait_stages: SmallVec<[vk::PipelineStageFlags; 4]> = SmallVec::with_capacity(wait_len + 1);
            let mut wait_values: SmallVec<[u64; 4]> = SmallVec::with_capacity(wait_len + 1);
            for (sem, stage, _) in &list.wait_semaphores {
                wait_sems.push(*sem);
                wait_stages.push(*stage);
                wait_values.push(0);
            }
            if list.wait_compute_value > 0
                && let Some(cq) = &i.compute
            {
                wait_sems.push(cq.timeline);
                wait_stages.push(vk::PipelineStageFlags::ALL_COMMANDS);
                wait_values.push(list.wait_compute_value);
            }
            let mut timeline = vk::TimelineSemaphoreSubmitInfo::default()
                .wait_semaphore_values(&wait_values)
                .signal_semaphore_values(&signal_values[..signal_len]);
            let mut info = vk::SubmitInfo::default()
                .command_buffers(&buffers)
                .signal_semaphores(&signals_arr[..signal_len])
                .push_next(&mut timeline);
            if !wait_sems.is_empty() {
                info = info.wait_semaphores(&wait_sems).wait_dst_stage_mask(&wait_stages);
            }
            check("submit", i.device.queue_submit(*queue, &[info], vk::Fence::null()))?;
            i.signalled.store(value, Ordering::SeqCst);
            for (_, _, fence_cell) in list.wait_semaphores.drain(..) {
                fence_cell.store(value, Ordering::Release);
            }
            let submitted = Submitted {
                pool: std::mem::replace(&mut list.pool, vk::CommandPool::null()),
                buffer: list.buffer,
                uploads: std::mem::take(&mut list.uploads),
                descriptors: std::mem::take(&mut list.descriptors),
                _keep: std::mem::take(&mut list.keep),
            };
            let ahead = {
                let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                in_flight.push((value, submitted));
                in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
            };
            drop(queue);
            // Without a window nothing else paces the CPU: it waits here for the GPU to come within reach.
            if let Some(oldest) = ahead {
                i.wait(oldest)?;
            }
            Ok(value)
        }
    }

    /// Waits until the GPU has reached fence `value`.
    pub fn wait(&self, value: u64) -> Result<(), String> {
        self.inner.wait(value)
    }

    /// Waits until the dedicated async compute queue has reached fence `value`.
    pub fn wait_compute(&self, value: u64) -> Result<(), String> {
        self.inner.wait_compute(value)
    }

    /// Whether the adapter exposed a dedicated async compute queue family.
    pub fn supports_async_compute(&self) -> bool {
        self.inner.compute.is_some()
    }

    /// The GPU's time per frame is not measured on this backend (WebGPU measures it for dynamic resolution).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        None
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.signalled.load(Ordering::SeqCst)
    }

    /// Whether the GPU has reached fence `value` (of [`Device::submit`]), without waiting.
    pub fn reached(&self, value: u64) -> bool {
        self.inner.completed() >= value
    }

    /// Chunks of upload memory made so far: lists reuse those the GPU is done with.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_chunks.load(Ordering::Relaxed)
    }

    pub fn accel_buffers_made(&self) -> u64 {
        self.inner.accel_pool.made.load(Ordering::Relaxed)
    }

    /// Waits for everything submitted across graphics and async compute queues.
    pub fn wait_idle(&self) -> Result<(), String> {
        self.inner.wait(self.inner.signalled.load(Ordering::SeqCst))?;
        if let Some(cq) = &self.inner.compute {
            self.inner.wait_compute(cq.signalled.load(Ordering::SeqCst))?;
        }
        Ok(())
    }

    /// Whether compute kernels can trace rays (`VK_KHR_ray_query`): what [`CommandList::build_blas`] and
    /// [`CommandList::build_tlas`] need.
    pub fn ray_queries(&self) -> bool {
        self.inner.accel.is_some()
    }

    pub fn bindless(&self) -> bool {
        self.inner.bindless.is_some()
    }

    pub fn compact_storage(&self) -> bool {
        self.inner.compact_storage
    }

    pub fn supports_indirect_first_instance(&self) -> bool {
        self.inner.max_draws > 1
    }

    pub fn bindless_index(&self, v: &View) -> Option<u32> {
        let bindless = self.inner.bindless.as_ref()?;
        if v.inner.sampled == vk::ImageView::null() || v.desc().dimension != Dimension::D2 || v.inner.layers.len() != 1
        {
            return None;
        }
        let cached = v.inner.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let mut slots = bindless.slots.lock().unwrap_or_else(|e| e.into_inner());
        let cached = v.inner.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let index = if let Some(i) = slots.free.pop() {
            i
        } else if slots.next < bindless.limit {
            let i = slots.next;
            slots.next += 1;
            i
        } else {
            return None;
        };
        let info = [vk::DescriptorImageInfo::default()
            .image_view(v.inner.sampled)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write = [vk::WriteDescriptorSet::default()
            .dst_set(bindless.set)
            .dst_binding(0)
            .dst_array_element(index)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .image_info(&info)];
        // SAFETY: `v.inner.sampled` stays alive until `ViewInner::drop`, which runs after GPU completion.
        unsafe { self.inner.device.update_descriptor_sets(&write, &[]) };
        v.inner.bindless_slot.store(index, Ordering::Release);
        Some(index)
    }

    /// The pixels of the view's first mip and layer as tightly packed rows (blocks for compressed formats), top row
    /// first; of a depth-stencil texture, the depth. Waits for the GPU.
    pub fn read_back(&self, v: &View) -> Result<Vec<u8>, String> {
        let tex = &v.inner.texture;
        let (row, rows) = tex.desc.format.rows(v.width, v.height);
        let total = row as u64 * rows as u64;
        let buffer = self.create_buffer(total, BufferUsage::MAP_READ)?;
        let mut list = self.command_list()?;
        let (mip, layer) = (v.inner.mips.start, v.inner.layers.start);
        list.transition_range(tex, mip..mip + 1, layer..layer + 1, State::CopySource);
        list.flush_barriers();
        list.end_rendering();
        list.keep(&buffer.inner);
        let region = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: tex.aspect & !vk::ImageAspectFlags::STENCIL,
                mip_level: mip,
                base_array_layer: layer,
                layer_count: 1,
            })
            .image_extent(vk::Extent3D { width: v.width, height: v.height, depth: 1 });
        // SAFETY: the image is in the copy source layout and kept by the list, like the buffer.
        unsafe {
            self.inner.device.cmd_copy_image_to_buffer(
                list.buffer,
                tex.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer.inner.buffer,
                &[region],
            )
        };
        let value = self.submit(list)?;
        self.wait(value)?;
        let mut out = self.read_start(&buffer, total)?;
        out.truncate(total as usize);
        Ok(out)
    }

    /// The validation layer's warnings and errors since the last call (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.inner.messages.all.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.wait_idle();
    }
}

/// What [`Device::new`] makes after the instance.
pub(super) struct DeviceParts {
    pub(super) adapter: Adapter,
    pub(super) device: ash::Device,
    pub(super) limits: vk::PhysicalDeviceLimits,
    pub(super) vendor_device: (u32, u32),
    pub(super) depth_stencil: vk::Format,
    pub(super) timeline: vk::Semaphore,
    pub(super) compute_timeline: Option<vk::Semaphore>,
    pub(super) layouts: (vk::DescriptorSetLayout, vk::DescriptorSetLayout, vk::PipelineLayout),
    /// With ray queries: the alignment of scratch memory of builds.
    pub(super) rays: Option<u64>,
    /// `multiDrawIndirect` and `drawIndirectFirstInstance` are on.
    pub(super) multi_draw: bool,
    pub(super) dgc: bool,
    /// `VK_EXT_robustness2::nullDescriptor` is enabled.
    pub(super) null_descriptors: bool,
    /// Persistent bindless sampled-image limit (0 when unsupported).
    pub(super) bindless_limit: u32,
    /// Extended compact storage image formats (`R8`, `R16F`, `RG16F`, `B10G11R11`) supported.
    pub(super) compact_storage: bool,
}

/// Atomically writes `cache` to `path` (temp file + rename so concurrent processes cannot corrupt it).
pub(super) unsafe fn save_vk_pipeline_cache(
    device: &ash::Device,
    cache: vk::PipelineCache,
    path: &std::path::Path,
) -> Result<usize, String> {
    let data = unsafe { check("pipeline cache data", device.get_pipeline_cache_data(cache))? };
    if data.is_empty() {
        return Ok(0);
    }
    crate::program::write_cache_file(path, &data).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(data.len())
}

/// The window's surface.
pub(super) fn surface(i: &Inner, window: &zengine_platform::Window) -> Result<vk::SurfaceKHR, String> {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
    let native = window.native();
    let handle = native.window_handle().map_err(|e| format!("Vulkan: no window handle: {e}"))?.as_raw();
    let display = native.display_handle().map_err(|e| format!("Vulkan: no display handle: {e}"))?.as_raw();
    // SAFETY: the handles are the window's, which outlives the call (and the caller keeps it for the chain).
    unsafe {
        match (handle, display) {
            #[cfg(windows)]
            (RawWindowHandle::Win32(h), _) => {
                let info = vk::Win32SurfaceCreateInfoKHR::default()
                    .hinstance(h.hinstance.map_or(0, |i| i.get()))
                    .hwnd(h.hwnd.get());
                let make = ash::khr::win32_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_win32_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Xlib(h), raw_window_handle::RawDisplayHandle::Xlib(d)) => {
                let dpy = d.display.map_or(std::ptr::null_mut(), |p| p.as_ptr());
                let info = vk::XlibSurfaceCreateInfoKHR::default().dpy(dpy.cast()).window(h.window);
                let make = ash::khr::xlib_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_xlib_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Xcb(h), raw_window_handle::RawDisplayHandle::Xcb(d)) => {
                let connection = d.connection.map_or(std::ptr::null_mut(), |p| p.as_ptr());
                let info = vk::XcbSurfaceCreateInfoKHR::default().connection(connection.cast()).window(h.window.get());
                let make = ash::khr::xcb_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_xcb_surface(&info, None))
            }
            #[cfg(all(unix, not(target_vendor = "apple")))]
            (RawWindowHandle::Wayland(h), raw_window_handle::RawDisplayHandle::Wayland(d)) => {
                let info = vk::WaylandSurfaceCreateInfoKHR::default()
                    .display(d.display.as_ptr().cast())
                    .surface(h.surface.as_ptr().cast());
                let make = ash::khr::wayland_surface::Instance::new(&i.entry, &i.instance);
                check("surface", make.create_wayland_surface(&info, None))
            }
            (other, _) => Err(format!("Vulkan: a window of a kind it cannot present to: {other:?}")),
        }
    }
}

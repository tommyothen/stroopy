use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub struct CudaStatus {
    pub build_feature: bool,
    pub runtime_available: bool,
    pub forced: bool,
    pub disabled: bool,
}

static CUDA_STATUS: OnceLock<CudaStatus> = OnceLock::new();

pub fn cuda_status() -> CudaStatus {
    *CUDA_STATUS.get_or_init(detect_cuda_status)
}

pub fn cuda_enabled(component: &str, requested: bool) -> bool {
    let status = cuda_status();
    tracing::info!(
        "{} CUDA: requested={}, build_feature={}, runtime_available={}, forced={}, disabled={}",
        component,
        requested,
        status.build_feature,
        status.runtime_available,
        status.forced,
        status.disabled
    );

    if !requested {
        return false;
    }

    if !status.build_feature {
        tracing::warn!(
            "{} CUDA requested, but murmurd was built without the cuda feature. Rebuild/run with: source scripts/build-env.sh && cargo run --release -p murmurd --features cuda",
            component
        );
        return false;
    }

    if status.disabled {
        tracing::warn!(
            "{} CUDA requested, but MURMUR_DISABLE_CUDA is set; using CPU",
            component
        );
        return false;
    }

    if !status.runtime_available {
        tracing::warn!(
            "{} CUDA requested, but `nvidia-smi -L` failed. The NVIDIA driver is not visible to this process, so Murmur cannot use the GPU.",
            component
        );
        return false;
    }

    true
}

fn detect_cuda_status() -> CudaStatus {
    let build_feature = cfg!(feature = "cuda");

    if std::env::var_os("MURMUR_DISABLE_CUDA").is_some() {
        return CudaStatus {
            build_feature,
            runtime_available: false,
            forced: false,
            disabled: true,
        };
    }

    if std::env::var_os("MURMUR_FORCE_CUDA").is_some() {
        return CudaStatus {
            build_feature,
            runtime_available: true,
            forced: true,
            disabled: false,
        };
    }

    let runtime_available = Command::new("nvidia-smi")
        .arg("-L")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());

    CudaStatus {
        build_feature,
        runtime_available,
        forced: false,
        disabled: false,
    }
}

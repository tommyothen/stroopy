# Sourced by the wrappers. NVIDIA's driver is closed and has to match the kernel
# module, so it comes from the host. Only its own libraries are linked in: the
# rest of the host's library folder would clash with the ones from Nix.
nvidiaDriver() {
  local host icd version links
  for host in /usr/lib/x86_64-linux-gnu /usr/lib64 /usr/lib; do
    [[ -e $host/libGLX_nvidia.so.0 ]] && break
  done
  for icd in /usr/share/vulkan/icd.d/nvidia_icd.json /etc/vulkan/icd.d/nvidia_icd.json; do
    [[ -e $icd ]] && break
  done
  [[ -e $host/libGLX_nvidia.so.0 && -e $icd && -d ${XDG_RUNTIME_DIR:-} ]] || return 0

  # Named after the driver, so an update gets fresh links.
  version=$(@coreutils@/bin/readlink -f "$host/libGLX_nvidia.so.0")
  links=$XDG_RUNTIME_DIR/stroopy-nvidia-${version##*.so.}
  if [[ ! -d $links ]]; then
    @coreutils@/bin/mkdir -p "$links.$$"
    @coreutils@/bin/ln -s "$host"/libnvidia-*.so* "$host"/libGLX_nvidia.so* "$host"/libEGL_nvidia.so* "$links.$$/"
    # Another program may have got there first.
    @coreutils@/bin/mv -T "$links.$$" "$links" 2>/dev/null || @coreutils@/bin/rm -rf "$links.$$"
  fi

  export LD_LIBRARY_PATH=$links:@libraries@${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
  VK_DRIVER_FILES=$icd:$VK_DRIVER_FILES
}
nvidiaDriver

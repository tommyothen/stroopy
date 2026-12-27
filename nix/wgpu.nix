{ wgpu-native, vulkan-loader, lib }:

wgpu-native.overrideAttrs (old: {
  patches = (old.patches or [ ]) ++ [ ../window/wgpu-memory.patch ];
  # wgpu opens the Vulkan loader at runtime with dlopen.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath [ vulkan-loader ]} "$out/lib/libwgpu_native.so"
  '';
})

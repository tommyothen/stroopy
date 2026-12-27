{ llama-cpp, lib, nodejs_latest, npmHooks, shaderc }:

(llama-cpp.override {
  vulkanSupport = true;
  cpuArchDynamicDispatch = false;
}).overrideAttrs (old: {
  # Use the packaged shader compiler. Upstream fetches its own during the build.
  buildInputs = old.buildInputs ++ [ shaderc ];
  postPatch = ''
    substituteInPlace ggml/src/ggml-vulkan/CMakeLists.txt \
      --replace-fail 'include(cmake/shaderc.cmake)' 'find_package(PkgConfig REQUIRED)' \
      --replace-fail 'ggml_vk_add_shaderc()' 'pkg_check_modules(shaderc REQUIRED IMPORTED_TARGET shaderc)' \
      --replace-fail 'ggml-vulkan::shaderc' 'PkgConfig::shaderc'
  '';

  # Skip the embedded chat app. Stroopy uses the local HTTP API.
  nativeBuildInputs = lib.subtractLists [ nodejs_latest npmHooks.npmConfigHook ] old.nativeBuildInputs;
  npmDeps = null;
  preConfigure = "";
  cmakeFlags = old.cmakeFlags ++ [ "-DLLAMA_USE_PREBUILT_UI=OFF" ];
  doCheck = false;
})

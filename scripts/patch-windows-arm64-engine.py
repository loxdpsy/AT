#!/usr/bin/env python3
"""Windows ARM64 changes to Bergamot's inference/ source, applied by .github/workflows/engine.yml.

Run only on Windows ARM64, with the path to Bergamot's inference/ folder. Each change is guarded by
`_WIN32 && _M_ARM64` in the source, so the other platforms' code is unchanged.

1. AlignedVector (src/translator/aligned.h) allocates with malloc and aligns by hand, and frees with free. On this
   toolchain (clang-cl for arm64 with the static UCRT), _aligned_malloc and _aligned_free were the cause of a
   `brk #1` trap in getModelMemoryFromConfig when the first model was released. The malloc path did not trap, and the
   English to French smoke test passed on windows-11-arm with it (probe runs 46285008402).
2. loadFileToMemory reads the file with fopen and fread into the aligned buffer.
3. The model loop refers to each model string instead of copying it, and the .bin check compares bytes.
"""
import pathlib
import sys

inference = pathlib.Path(sys.argv[1])


def patch(path, edits):
    text = path.read_text(encoding="utf-8")
    for anchor, replacement in edits:
        count = text.count(anchor)
        if count != 1:
            sys.exit(f"{path}: anchor found {count} times: {anchor[:60]!r}")
        text = text.replace(anchor, replacement)
    path.write_text(text, encoding="utf-8")


GUARD = "#if defined(_WIN32) && defined(_M_ARM64)"

patch(inference / "src/translator/aligned.h", [
    ("#pragma once\n", "#pragma once\n#include <cstdint>\n"),
    (
        "#ifdef _MSC_VER\n      mem_ = static_cast<T*>(_aligned_malloc(size * sizeof(T), alignment));\n",
        GUARD + "\n"
        "      {\n"
        "        void* raw = std::malloc(size * sizeof(T) + alignment + sizeof(void*));\n"
        "        if (!raw) std::abort();\n"
        "        uintptr_t q = (reinterpret_cast<uintptr_t>(raw) + sizeof(void*) + alignment - 1) & ~(uintptr_t)(alignment - 1);\n"
        "        mem_ = reinterpret_cast<T*>(q);\n"
        "        *(reinterpret_cast<void**>(q) - 1) = raw;\n"
        "      }\n"
        "#elif defined(_MSC_VER)\n"
        "      mem_ = static_cast<T*>(_aligned_malloc(size * sizeof(T), alignment));\n",
    ),
    (
        "#ifdef _MSC_VER\n      _aligned_free(mem_);\n",
        GUARD + "\n"
        "      if (mem_) std::free(*(reinterpret_cast<void**>(mem_) - 1));\n"
        "#elif defined(_MSC_VER)\n"
        "      _aligned_free(mem_);\n",
    ),
])

patch(inference / "src/translator/byte_array_util.cpp", [
    ("#include \"byte_array_util.h\"\n", "#include \"byte_array_util.h\"\n\n#include <cstdio>\n#include <cstring>\n"),
    (
        "    const auto model = models[i];\n",
        GUARD + "\n    const std::string& model = models[i];\n#else\n    const auto model = models[i];\n#endif\n",
    ),
    (
        "    if (marian::io::isBin(model)) {\n",
        GUARD + "\n"
        "    if (model.size() >= 4 && std::memcmp(model.data() + model.size() - 4, \".bin\", 4) == 0) {\n"
        "#else\n"
        "    if (marian::io::isBin(model)) {\n"
        "#endif\n",
    ),
    (
        "AlignedMemory loadFileToMemory(const std::string& path, size_t alignment) {\n",
        "AlignedMemory loadFileToMemory(const std::string& path, size_t alignment) {\n"
        + GUARD + "\n"
        "  FILE* wf = std::fopen(path.c_str(), \"rb\");\n"
        "  ABORT_IF(!wf, \"Failed opening file stream: {}\", path);\n"
        "  std::fseek(wf, 0, SEEK_END);\n"
        "  const size_t wsize = static_cast<size_t>(std::ftell(wf));\n"
        "  std::rewind(wf);\n"
        "  AlignedMemory wmem(wsize, alignment);\n"
        "  const size_t wread = std::fread(reinterpret_cast<char*>(wmem.begin()), 1, wsize, wf);\n"
        "  std::fclose(wf);\n"
        "  ABORT_IF(wread != wsize, \"Error reading file {}\", path);\n"
        "  return wmem;\n"
        "#else\n",
    ),
    (
        "  ABORT_IF(alignedMemory.size() != fileSize, \"Error reading file {}\", path);\n  return alignedMemory;\n}\n",
        "  ABORT_IF(alignedMemory.size() != fileSize, \"Error reading file {}\", path);\n  return alignedMemory;\n#endif\n}\n",
    ),
])
print("Windows ARM64 engine sources patched")

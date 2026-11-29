import sys
p = sys.argv[1]
s = open(p, encoding="utf-8").read()
a = "      mem_ = static_cast<T*>(_aligned_malloc(size * sizeof(T), alignment));"
assert a in s, "malloc anchor"
alloc = ("      { void* raw = std::malloc(size * sizeof(T) + alignment + sizeof(void*)); if (!raw) std::abort();\n"
         "        uintptr_t q = (reinterpret_cast<uintptr_t>(raw) + sizeof(void*) + alignment - 1) & ~(uintptr_t)(alignment - 1);\n"
         "        mem_ = reinterpret_cast<T*>(q); *(reinterpret_cast<void**>(q) - 1) = raw; }")
s = s.replace(a, alloc)
r = "      _aligned_free(mem_);"
assert r in s, "free anchor"
s = s.replace(r, "      if (mem_) std::free(*(reinterpret_cast<void**>(mem_) - 1));")
s = "#include <cstdint>\n#include <cstdio>\n" + s
open(p, "w", encoding="utf-8").write(s)
print("aligned.h patched for the malloc probe")

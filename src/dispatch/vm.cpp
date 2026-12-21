// Part of the dispatch VM module. luau0-src builds these 0.748 APIs
// with C linkage but doesn't export an include directory to consumers.
#include <cstddef>
#include <cstdint>
#include <cstdlib>

extern "C" {
struct lua_State;
struct lua_Debug;
struct lua_CompileOptions;
char* luau_compile(const char*, size_t, lua_CompileOptions*, size_t*);
int luau_load(lua_State*, const char*, const char*, size_t, int);
void* lua_getthreaddata(lua_State*);
void lua_pushnil(lua_State*);
[[noreturn]] void lua_error(lua_State*);

// The compiler can throw (e.g. std::bad_alloc) and has no protected API.
// Only pass bytecode produced here, never a buffer supplied by the caller.
bool dispatch_load(lua_State* state, const char* text, size_t len,
                   lua_CompileOptions* options) noexcept {
    char* code = nullptr;
    bool ok = false;
    try {
        size_t size = 0;
        code = luau_compile(text, len, options, &size);
        ok = code && luau_load(state, "dispatch", code, size, 0) == 0;
    } catch (...) {
        // Compilation and loading are one staging failure.
    }
    std::free(code);
    return ok;
}

// Runs only inside lua_pcall. lua_error throws to Luau's protected
// frame; raising it in a Rust hook would unwind through Rust instead.
void dispatch_step(lua_State* state, lua_Debug*) {
    auto& fuel = *static_cast<uint64_t*>(lua_getthreaddata(state));
    if (fuel == 0) {
        fuel = UINT64_MAX;
        lua_pushnil(state); // the debug hook has LUA_MINSTACK slots
        lua_error(state);
    }
    --fuel;
}
}

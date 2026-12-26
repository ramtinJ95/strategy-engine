// Part of the rules VM module. luau0-src builds these 0.748 APIs
// with C linkage but doesn't export an include directory to consumers.
//
// Everything that can raise a Luau error is here, under lua_cpcall: Rust
// frames are never unwound. Rust only fills in a Call and answers a host
// function, and neither can raise.
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <exception>

extern "C" {
struct lua_State;
struct lua_Debug;
struct lua_CompileOptions;
typedef int (*lua_CFunction)(lua_State*);
typedef int (*lua_Continuation)(lua_State*, int);
char* luau_compile(const char*, size_t, lua_CompileOptions*, size_t*);
int luau_load(lua_State*, const char*, const char*, size_t, int);
void* lua_getthreaddata(lua_State*);
void lua_setthreaddata(lua_State*, void*);
int lua_cpcall(lua_State*, lua_CFunction, void*);
void lua_call(lua_State*, int, int);
[[noreturn]] void lua_error(lua_State*);
[[noreturn]] void luaL_errorL(lua_State*, const char*, ...);
int lua_gc(lua_State*, int, int);
int lua_gettop(lua_State*);
void lua_settop(lua_State*, int);
int lua_type(lua_State*, int);
double lua_tonumberx(lua_State*, int, int*);
const char* lua_tolstring(lua_State*, int, size_t*);
int lua_toboolean(lua_State*, int);
void lua_pushnil(lua_State*);
void lua_pushnumber(lua_State*, double);
void lua_pushlstring(lua_State*, const char*, size_t);
void lua_pushboolean(lua_State*, int);
void lua_pushcclosurek(lua_State*, lua_CFunction, const char*, int, lua_Continuation);
void lua_createtable(lua_State*, int, int);
void lua_rawset(lua_State*, int);
void lua_rawseti(lua_State*, int, int);
void lua_rawsetfield(lua_State*, int, const char*);
int lua_rawgetfield(lua_State*, int, const char*);
int lua_rawgeti(lua_State*, int, int);
void lua_setreadonly(lua_State*, int, int);
int lua_next(lua_State*, int);

// The same values and layouts as in vm.rs.
constexpr int REGISTRY = -1000000 - 2000;
constexpr int GLOBALS = REGISTRY - 2;
constexpr int GCCOLLECT = 2;
enum Type { TNIL = 0, TBOOLEAN = 1, TNUMBER = 3, TSTRING = 5, TTABLE = 6, TFUNCTION = 7 };
enum Kind : uint32_t { NIL, NUMBER, TEXT, FLAG, FUNCTION, OTHER, REFUSED, LIST, RECORD };

struct Value {
    uint32_t kind;
    // How many items a LIST or fields a RECORD has. They come after it.
    double number;
    const char* text;
    size_t len;
};

struct Call {
    uint64_t fuel;
    // Null to list what the module or the voice declares.
    const char* handler;
    // Which of the module's voices, from 1, or 0 for the module itself.
    size_t voice;
    // The table it is given, with all it holds.
    const Value* facts;
    // The names of the host functions: the questions, then the orders.
    const Value* hosts;
    size_t questions;
    size_t orders;
    // Rust, and it never raises. A REFUSED reply holds the reason. The reply
    // is one value with all it holds, good until the next, and its length. It
    // takes what the row costs out of the fuel, or refuses.
    const Value* (*answer)(void*, size_t, const Value*, size_t, uint64_t*, size_t*);
    void* context;
    Value result;
    bool collect;
};

struct Chunk {
    const char* code;
    size_t size;
};
}

namespace {
void charge(lua_State* state, uint64_t steps) {
    auto& call = *static_cast<Call*>(lua_getthreaddata(state));
    if (call.fuel < steps) {
        call.fuel = UINT64_MAX;
        lua_pushnil(state); // a hook or a C function has LUA_MINSTACK slots
        lua_error(state);
    }
    call.fuel -= steps;
}

// Text stays valid while its value is on the stack.
Value peek(lua_State* state, int at) {
    Value value = {NIL, 0, nullptr, 0};
    switch (lua_type(state, at)) {
    case TNIL:
        break;
    case TNUMBER:
        value.kind = NUMBER;
        value.number = lua_tonumberx(state, at, nullptr);
        break;
    case TSTRING:
        value.kind = TEXT;
        value.text = lua_tolstring(state, at, &value.len);
        break;
    case TBOOLEAN:
        value.kind = FLAG;
        value.number = lua_toboolean(state, at);
        break;
    default:
        value.kind = lua_type(state, at) == TFUNCTION ? FUNCTION : OTHER;
    }
    return value;
}

void push(lua_State* state, const Value& value) {
    switch (value.kind) {
    case NUMBER:
        return lua_pushnumber(state, value.number);
    case TEXT:
        return lua_pushlstring(state, value.text, value.len);
    case FLAG:
        return lua_pushboolean(state, value.number != 0);
    case REFUSED:
        luaL_errorL(state, "%.*s", int(value.len), value.text);
    default:
        return lua_pushnil(state);
    }
}

// Push an answer and return what comes after it. Rust nests a few deep at
// most, so LUA_MINSTACK slots are enough.
const Value* push_all(lua_State* state, const Value* at) {
    const Value& value = *at++;
    const int count = int(value.number);
    if (value.kind == LIST) {
        lua_createtable(state, count, 0);
        for (int i = 1; i <= count; ++i) {
            at = push_all(state, at);
            lua_rawseti(state, -2, i);
        }
    } else if (value.kind == RECORD) {
        lua_createtable(state, 0, count);
        for (int i = 0; i < count; ++i) {
            push(state, *at++);
            at = push_all(state, at);
            lua_rawset(state, -3);
        }
    } else {
        push(state, value);
    }
    return at;
}

// What a host function takes: DISPATCH_ARGS values from abi.rs, and as many
// items as this in lists.
constexpr int ARGS = DISPATCH_ARGS;
constexpr int ITEMS = 64;

// Whether a table holds this many items and nothing else.
bool only(lua_State* state, int at, int items) {
    const int top = lua_gettop(state);
    int found = 0;
    lua_pushnil(state);
    while (found <= items && lua_next(state, at)) {
        ++found;
        lua_settop(state, top + 1);
    }
    lua_settop(state, top);
    return found == items;
}

// Lay out the value at `at` from args[used] on, before the slot `end`. A table
// is a LIST of its items from 1 on, or OTHER if it has a gap or anything beside
// them. The text of the items stays valid, as the table holds them.
int lay(lua_State* state, int at, Value* args, int used, int end) {
    if (lua_type(state, at) != TTABLE) {
        args[used++] = peek(state, at);
        return used;
    }
    const int top = lua_gettop(state);
    Value& list = args[used++];
    list = {LIST, 0, nullptr, 0};
    for (int i = 1; lua_rawgeti(state, at, i) != TNIL; ++i) {
        if (used == end)
            luaL_errorL(state, "a list holds at most %d", ITEMS);
        args[used++] = peek(state, -1);
        list.number = i;
        lua_settop(state, top);
    }
    lua_settop(state, top);
    if (!only(state, at, int(list.number))) {
        used -= int(list.number);
        list.kind = OTHER;
    }
    return used;
}

// Every host function: its row is its upvalue.
int host(lua_State* state) {
    auto& call = *static_cast<Call*>(lua_getthreaddata(state));
    const auto row = size_t(lua_tonumberx(state, GLOBALS - 1, nullptr));
    Value args[ARGS + ITEMS];
    const int count = lua_gettop(state);
    if (count > ARGS)
        luaL_errorL(state, "too many arguments");
    int used = 0;
    // With room for the arguments that are still to come.
    for (int at = 1; at <= count; ++at)
        used = lay(state, at, args, used, ITEMS + at);
    size_t length = 0;
    const Value* reply = call.answer(call.context, row, args, size_t(used), &call.fuel, &length);
    charge(state, length - 1);
    push_all(state, reply);
    return 1;
}

void host_table(lua_State* state, const Call& call, size_t from, size_t to) {
    lua_createtable(state, 0, int(to - from));
    for (size_t row = from; row < to; ++row) {
        push(state, call.hosts[row]);
        lua_pushnumber(state, double(row));
        lua_pushcclosurek(state, host, nullptr, 1, nullptr);
        lua_rawset(state, -3);
    }
    lua_setreadonly(state, -1, 1);
}

// Raise the text in the thread data as this call's error.
int fail(lua_State* state) {
    const auto* what = static_cast<const char*>(lua_getthreaddata(state));
    lua_pushlstring(state, what, std::strlen(what));
    lua_error(state);
}

int install(lua_State* state) {
    const auto& chunk = *static_cast<const Chunk*>(lua_getthreaddata(state));
    if (luau_load(state, "=line", chunk.code, chunk.size, 0) != 0)
        lua_error(state);
    lua_rawsetfield(state, REGISTRY, "module");
    // With its globals read-only and a fresh start for every call, nothing
    // that a script writes outlives the call.
    lua_setreadonly(state, GLOBALS, 1);
    return 0;
}

int enter(lua_State* state) {
    auto& call = *static_cast<Call*>(lua_getthreaddata(state));
    if (call.collect)
        lua_gc(state, GCCOLLECT, 0);
    lua_settop(state, 0);
    lua_rawgetfield(state, REGISTRY, "module");
    lua_call(state, 0, -1);
    if (lua_gettop(state) != 1 || lua_type(state, 1) != TTABLE) {
        const Value wrong = {REFUSED, 0, "a module returns one table", 26};
        push(state, wrong);
    }
    // Where the table with the handlers is.
    int from = 1;
    if (call.voice != 0) {
        lua_rawgetfield(state, 1, "voices");
        lua_rawgeti(state, 2, int(call.voice));
        from = 3;
        if (lua_type(state, from) != TTABLE)
            luaL_errorL(state, "a voice is a table");
    }
    if (!call.handler) {
        lua_pushnil(state);
        while (lua_next(state, from)) {
            Value entry[2 + ITEMS] = {peek(state, from + 1)};
            const int used = lay(state, from + 2, entry, 1, 2 + ITEMS);
            size_t length = 0;
            push_all(state, call.answer(call.context, 0, entry, size_t(used), &call.fuel, &length));
            lua_settop(state, from + 1);
        }
        return 0;
    }
    lua_rawgetfield(state, from, call.handler);
    push_all(state, call.facts);
    lua_setreadonly(state, -1, 1);
    int args = 1;
    if (call.questions + call.orders != 0) {
        host_table(state, call, 0, call.questions);
        host_table(state, call, call.questions, call.questions + call.orders);
        args = 3;
    }
    lua_call(state, args, -1);
    // Only a lone number is a result; text would not outlive the stack.
    if (lua_gettop(state) == from + 1 && lua_type(state, from + 1) == TNUMBER)
        call.result = peek(state, from + 1);
    return 0;
}
} // namespace

extern "C" {
// The compiler can throw (e.g. std::bad_alloc) and has no protected API.
// Only pass bytecode produced here, never a buffer supplied by the caller.
// A failure leaves its message on the stack, if it has one.
int dispatch_compile(lua_State* state, const char* text, size_t len,
                     lua_CompileOptions* options, char** out_code, size_t* out_size) noexcept {
    *out_code = nullptr;
    *out_size = 0;
    try {
        *out_code = luau_compile(text, len, options, out_size);
    } catch (const std::exception& error) {
        // Leave what went wrong as the message of a failed protected call.
        lua_setthreaddata(state, const_cast<char*>(error.what()));
        const int status = lua_cpcall(state, fail, nullptr);
        lua_setthreaddata(state, nullptr);
        return status;
    } catch (...) {
        // Compilation and loading are one staging failure.
        return -1;
    }
    return *out_code ? 0 : -1;
}

void dispatch_free(char* code) noexcept {
    std::free(code);
}

int dispatch_install(lua_State* state, const char* code, size_t size) noexcept {
    Chunk chunk = {code, size};
    lua_setthreaddata(state, &chunk);
    const int status = lua_cpcall(state, install, nullptr);
    lua_setthreaddata(state, nullptr);
    return status;
}

int dispatch_call(lua_State* state, Call* call) noexcept {
    lua_setthreaddata(state, call);
    const int status = lua_cpcall(state, enter, nullptr);
    lua_setthreaddata(state, nullptr);
    return status;
}

// Runs only inside lua_cpcall. lua_error throws to Luau's protected
// frame; raising it in a Rust hook would unwind through Rust instead.
void dispatch_step(lua_State* state, lua_Debug*) {
    charge(state, 1);
}
}

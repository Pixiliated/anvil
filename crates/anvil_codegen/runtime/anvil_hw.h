/* Anvil's hardware intrinsics on raw memory (docs/SPEC.md, "Hardware"): loads and stores of 8, 16,
 * 32 and 64 bits, the atomics, a fence and the spin-wait hint. Their arguments are checked before
 * they run (the generated code does that, as ir::HwCheck says), so here each is the access alone.
 *
 * Defined twice from this one text: anvil_core.c includes it, so the native backend has functions
 * to call (Cranelift would merge two loads of one address; a call it cannot see into is never
 * merged), and the release backend writes it into the program's C with ANV_HW_FN set to inline,
 * so a load there is one instruction. Volatile, so the C compiler keeps every access, in order,
 * at its width: device registers count reads and writes. Memory is little-endian and plain
 * accesses may be unaligned (x86-64 and AArch64 allow it); the atomics take 8 aligned bytes. */
#ifndef ANVIL_HW_H
#define ANVIL_HW_H

#ifndef ANV_HW_FN
#define ANV_HW_FN
#endif

ANV_HW_FN uint64_t anvil_hw_load8(uint64_t at) { return *(volatile uint8_t *)(uintptr_t)at; }
ANV_HW_FN uint64_t anvil_hw_load16(uint64_t at) { return *(volatile uint16_t *)(uintptr_t)at; }
ANV_HW_FN uint64_t anvil_hw_load32(uint64_t at) { return *(volatile uint32_t *)(uintptr_t)at; }
ANV_HW_FN uint64_t anvil_hw_load64(uint64_t at) { return *(volatile uint64_t *)(uintptr_t)at; }
ANV_HW_FN void anvil_hw_store8(uint64_t at, uint64_t v) { *(volatile uint8_t *)(uintptr_t)at = (uint8_t)v; }
ANV_HW_FN void anvil_hw_store16(uint64_t at, uint64_t v) { *(volatile uint16_t *)(uintptr_t)at = (uint16_t)v; }
ANV_HW_FN void anvil_hw_store32(uint64_t at, uint64_t v) { *(volatile uint32_t *)(uintptr_t)at = (uint32_t)v; }
ANV_HW_FN void anvil_hw_store64(uint64_t at, uint64_t v) { *(volatile uint64_t *)(uintptr_t)at = v; }

#if defined(_MSC_VER) && !defined(__clang__)
#include <intrin.h>
/* x64: a plain load is an acquire and a plain store a release; the barrier keeps the compiler from
 * moving other accesses across them. */
ANV_HW_FN uint64_t anvil_hw_atomic_load(uint64_t at) {
    uint64_t v = *(volatile uint64_t *)(uintptr_t)at;
    _ReadWriteBarrier();
    return v;
}
ANV_HW_FN void anvil_hw_atomic_store(uint64_t at, uint64_t v) {
    _ReadWriteBarrier();
    *(volatile uint64_t *)(uintptr_t)at = v;
}
ANV_HW_FN uint64_t anvil_hw_cas(uint64_t at, uint64_t expected, uint64_t desired) {
    return (uint64_t)_InterlockedCompareExchange64((volatile __int64 *)(uintptr_t)at, (__int64)desired,
                                                   (__int64)expected);
}
ANV_HW_FN uint64_t anvil_hw_fetch_add(uint64_t at, uint64_t delta) {
    return (uint64_t)_InterlockedExchangeAdd64((volatile __int64 *)(uintptr_t)at, (__int64)delta);
}
ANV_HW_FN void anvil_hw_fence(void) { _mm_mfence(); }
ANV_HW_FN void anvil_hw_pause(void) { _mm_pause(); }
#else
ANV_HW_FN uint64_t anvil_hw_atomic_load(uint64_t at) {
    return __atomic_load_n((volatile uint64_t *)(uintptr_t)at, __ATOMIC_ACQUIRE);
}
ANV_HW_FN void anvil_hw_atomic_store(uint64_t at, uint64_t v) {
    __atomic_store_n((volatile uint64_t *)(uintptr_t)at, v, __ATOMIC_RELEASE);
}
ANV_HW_FN uint64_t anvil_hw_cas(uint64_t at, uint64_t expected, uint64_t desired) {
    __atomic_compare_exchange_n((volatile uint64_t *)(uintptr_t)at, &expected, desired, 0, __ATOMIC_SEQ_CST,
                                __ATOMIC_SEQ_CST);
    return expected;
}
ANV_HW_FN uint64_t anvil_hw_fetch_add(uint64_t at, uint64_t delta) {
    return __atomic_fetch_add((volatile uint64_t *)(uintptr_t)at, delta, __ATOMIC_SEQ_CST);
}
ANV_HW_FN void anvil_hw_fence(void) { __atomic_thread_fence(__ATOMIC_SEQ_CST); }
ANV_HW_FN void anvil_hw_pause(void) {
#if defined(__x86_64__) || defined(__i386__)
    __builtin_ia32_pause();
#elif defined(__aarch64__)
    __asm__ __volatile__("yield");
#endif
}
#endif

#endif

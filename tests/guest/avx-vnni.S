/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Real VEX dot products, Linux signal frames and migration across every slot. */
.text
.global _start
_start:
    movl $7, %eax
    movl $1, %ecx
    cpuid
    testl $16, %eax
    jz fail
    movl $13, %eax
    movl $10, %edi
    leaq action(%rip), %rsi
    xorl %edx, %edx
    movl $8, %r10d
    syscall
    testq %rax, %rax
    jne fail
    xorl %r14d, %r14d
next_slot:
    movl $203, %eax
    xorl %edi, %edi
    movl $8, %esi
    leaq affinity(%rip), %rdx
    syscall
    testq %rax, %rax
    jne fail
    rdtscp
    cmpl %r14d, %ecx
    jne migration_fail
    vmovdqu ones(%rip), %ymm0
    vmovdqu twos(%rip), %ymm1
    vpxor %ymm2, %ymm2, %ymm2
    {vex} vpdpbusd %ymm1, %ymm0, %ymm2
    movl $39, %eax
    syscall
    movl %eax, %r12d
    movl $186, %eax
    syscall
    movl %eax, %esi
    movl %r12d, %edi
    movl $10, %edx
    movl $234, %eax
    syscall
    testq %rax, %rax
    jne fail
    /* The handler destroyed every YMM. Both inputs and the accumulator must
     * have returned through the standard Linux XSAVE signal frame. */
    {vex} vpdpbusd %ymm1, %ymm0, %ymm2
    vmovdqu %ymm2, result(%rip)
    leaq result(%rip), %rsi
    movl $8, %ecx
check_lane:
    cmpl $16, (%rsi)
    jne corrupt
    addq $4, %rsi
    loop check_lane
    rdtscp
    cmpl %r14d, %ecx
    jne migration_fail
    shlq $1, affinity(%rip)
    incl %r14d
    cmpl $20, %r14d
    jne next_slot
    cmpl $20, signals(%rip)
    jne fail
    movl $1, %eax
    movl $1, %edi
    leaq passed(%rip), %rsi
    movl $passed_end-passed, %edx
    syscall
    xorl %edi, %edi
    jmp finish
handler:
    incl signals(%rip)
    vzeroall
    ret
restorer:
    movl $15, %eax
    syscall
    ud2
migration_fail:
    movl $98, %edi
    jmp finish
corrupt:
    movl $99, %edi
    jmp finish
fail:
    movl $97, %edi
finish:
    movl $231, %eax
    syscall
    ud2
.section .rodata
.balign 32
ones: .fill 32, 1, 1
twos: .fill 32, 1, 2
action: .quad handler, 0x04000004, restorer, 0
passed: .ascii "AVX_VNNI slots=20 signals=20 lanes=8 result=16 PASS\n"
passed_end:
.data
.balign 8
affinity: .quad 1
.bss
.balign 32
result: .skip 32
signals: .skip 4
.section .note.GNU-stack,"",@progbits

/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Trusted CPL0 fixture. RDI names the private mailbox; R8 bits select
 * XSAVE (0) and FSGSBASE (1). Every instruction precedes one final OUT. */
.text
.code64
.global _start
_start:
    testq $1, %r8
    jz legacy
    movl $7, %eax
    xorl %edx, %edx
    xrstor64 0x1000(%rdi)
    xsave64 0x1400(%rdi)
    vzeroall
    fninit
    ldmxcsr 0xf00(%rdi)
    movl $7, %eax
    xorl %edx, %edx
    xrstor64 0x1400(%rdi)
    xsave64 0x1800(%rdi)
    jmp tls
legacy:
    fxrstor64 0x1000(%rdi)
    fxsave64 0x1400(%rdi)
.irp reg,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15
    pxor %xmm\reg, %xmm\reg
.endr
    fninit
    ldmxcsr 0xf00(%rdi)
    fxrstor64 0x1400(%rdi)
    fxsave64 0x1800(%rdi)
tls:
    testq $2, %r8
    jz msr_tls
    movq 0xe20(%rdi), %rax
    wrfsbase %rax
    movq 0xe28(%rdi), %rax
    wrgsbase %rax
    rdfsbase %rax
    movq %rax, 0xe00(%rdi)
    rdgsbase %rax
    movq %rax, 0xe08(%rdi)
    jmp done
msr_tls:
    movq 0xe20(%rdi), %rax
    movq %rax, %rdx
    shrq $32, %rdx
    movl $0xc0000100, %ecx
    wrmsr
    rdmsr
    shlq $32, %rdx
    orq %rdx, %rax
    movq %rax, 0xe00(%rdi)
    movq 0xe28(%rdi), %rax
    movq %rax, %rdx
    shrq $32, %rdx
    movl $0xc0000101, %ecx
    wrmsr
    rdmsr
    shlq $32, %rdx
    orq %rdx, %rax
    movq %rax, 0xe08(%rdi)
done:
    movb $0x7e, %al
    outb %al, $0xf4
    hlt

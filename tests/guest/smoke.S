/* SPDX-License-Identifier: GPL-3.0-or-later */
.text
.code64
.global _start
_start:
    movabsq $0x1122334455667788, %r12
    movabsq $0x8877665544332211, %r13
    movl $39, %eax
    syscall
    cmpq $0x1234, %rax
    jne fail
    movl $60, %eax
    xorl %edi, %edi
    syscall
    ud2
fail:
    movl $60, %eax
    movl $1, %edi
    syscall
    ud2
.org 0x100, 0x90
    ud2
.org 0x200, 0x90
    movabsq $0x700000, %rax
    movq (%rax), %rax
.org 0x300, 0x90
    movabsq $0x601000, %rax
    movq $1, (%rax)
.org 0x400, 0x90
    movabsq $0x602000, %rax
    jmp *%rax
.org 0x500, 0x90
    movabsq $0xffffffffffff0000, %rax
    movq (%rax), %rax
.org 0x600, 0x90
    outb %al, $0xf4
.org 0x700, 0x90
    movl $1, %eax
    cpuid
    testl %ecx, %ecx
    jne fail
    andl $0x07808171, %edx
    cmpl $0x07808171, %edx
    jne fail
    movl $60, %eax
    xorl %edi, %edi
    syscall
.org 0x800, 0x90
    movq %fs:0, %r12
    movq %gs:8, %r13
    pcmpeqb %xmm15, %xmm15
    fld1
    movl $39, %eax
    syscall
    movq %fs:0, %r14
    movq %gs:8, %r15
    movl $60, %eax
    xorl %edi, %edi
    syscall
.org 0x900, 0x90
    pause
    jmp .-2
.org 0xa00, 0x90
    movl $1, %eax
    movl $1, %edi
    leaq message(%rip), %rsi
    movl $message_end-message, %edx
    syscall
    movl $60, %eax
    xorl %edi, %edi
    syscall
message:
    .ascii "Hello from native amd64 on Trames/WHPX!\n"
message_end:
.org 0x1000, 0

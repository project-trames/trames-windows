/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Actual Linux ELF: Runtime owns every syscall, signal, process and VFS byte. */
.text
.global _start
_start:
    cmpq $2, (%rsp)
    jne fail
    movl $13, %eax
    movl $10, %edi
    leaq usr_action(%rip), %rsi
    xorl %edx, %edx
    movl $8, %r10d
    syscall
    testq %rax, %rax
    jne fail
    movl $39, %eax
    syscall
    movq %rax, %rdi
    movl $62, %eax
    movl $10, %esi
    syscall
    testq %rax, %rax
    jne fail
    cmpq $1, delivered(%rip)
    jne fail
    movl $9, %eax
    xorl %edi, %edi
    movl $8192, %esi
    movl $3, %edx
    movl $0x22, %r10d
    movq $-1, %r8
    xorl %r9d, %r9d
    syscall
    testq %rax, %rax
    js fail
    movq %rax, %r15
    movq $123, (%r15)
    movl $57, %eax
    syscall
    testq %rax, %rax
    js fail
    jz child
    movq %rax, %r12
    movl $61, %eax
    movq %r12, %rdi
    leaq status(%rip), %rsi
    xorl %edx, %edx
    xorl %r10d, %r10d
    syscall
    cmpq %r12, %rax
    jne fail
    cmpl $1792, status(%rip)
    jne fail
    cmpq $123, (%r15)
    jne fail
    movl $13, %eax
    movl $11, %edi
    leaq segv_action(%rip), %rsi
    xorl %edx, %edx
    movl $8, %r10d
    syscall
    testq %rax, %rax
    jne fail
    movl $10, %eax
    leaq 4096(%r15), %rdi
    movl $4096, %esi
    movl $1, %edx
    syscall
    testq %rax, %rax
    jne fail
fault:
    movq $99, 4096(%r15)
recovered:
    cmpq $1, rejected(%rip)
    jne fail
    movl $293, %eax
    leaq pipe_fds(%rip), %rdi
    movl $0x80000, %esi
    syscall
    testq %rax, %rax
    jne fail
    movl $1, %eax
    movl pipe_fds+4(%rip), %edi
    leaq pipe_data(%rip), %rsi
    movl $4, %edx
    syscall
    cmpq $4, %rax
    jne fail
    xorl %eax, %eax
    movl pipe_fds(%rip), %edi
    leaq buffer(%rip), %rsi
    movl $4, %edx
    syscall
    cmpq $4, %rax
    jne fail
    cmpl $0x65706970, buffer(%rip)
    jne fail
    movl $3, %eax
    movl pipe_fds(%rip), %edi
    syscall
    movl $3, %eax
    movl pipe_fds+4(%rip), %edi
    syscall
    movl $257, %eax
    movq $-100, %rdi
    leaq path(%rip), %rsi
    movl $0x242, %edx
    movl $0600, %r10d
    syscall
    testq %rax, %rax
    js fail
    movq %rax, %r12
    movl $1, %eax
    movq %r12, %rdi
    leaq file_data(%rip), %rsi
    movl $4, %edx
    syscall
    cmpq $4, %rax
    jne fail
    movl $8, %eax
    movq %r12, %rdi
    xorl %esi, %esi
    xorl %edx, %edx
    syscall
    testq %rax, %rax
    jne fail
    xorl %eax, %eax
    movq %r12, %rdi
    leaq buffer(%rip), %rsi
    movl $4, %edx
    syscall
    cmpq $4, %rax
    jne fail
    cmpl $0x6b736964, buffer(%rip)
    jne fail
    movl $3, %eax
    movq %r12, %rdi
    syscall
    movl $318, %eax
    leaq buffer(%rip), %rdi
    movl $16, %esi
    xorl %edx, %edx
    syscall
    cmpq $16, %rax
    jne fail
    movl $228, %eax
    movl $1, %edi
    leaq buffer(%rip), %rsi
    syscall
    testq %rax, %rax
    jne fail
    movl $35, %eax
    leaq delay(%rip), %rdi
    xorl %esi, %esi
    syscall
    testq %rax, %rax
    jne fail
    movl $11, %eax
    movq %r15, %rdi
    movl $8192, %esi
    syscall
    testq %rax, %rax
    jne fail
    movl $1, %eax
    movl $1, %edi
    leaq parent_text(%rip), %rsi
    movl $10, %edx
    syscall
    cmpq $10, %rax
    jne fail
    movl $60, %eax
    xorl %edi, %edi
    syscall
    ud2
child:
    movq $99, (%r15)
    movl $1, %eax
    movl $1, %edi
    leaq child_text(%rip), %rsi
    movl $6, %edx
    syscall
    cmpq $6, %rax
    jne fail
    movl $60, %eax
    movl $7, %edi
    syscall
    ud2
usr_handler:
    incq delivered(%rip)
    ret
segv_handler:
    cmpl $11, %edi
    jne fail
    cmpl $2, 8(%rsi)
    jne fail
    leaq 4096(%r15), %rax
    cmpq %rax, 16(%rsi)
    jne fail
    cmpq $14, 200(%rdx)
    jne fail
    leaq recovered(%rip), %rax
    movq %rax, 168(%rdx)
    incq rejected(%rip)
    ret
restorer:
    movl $15, %eax
    syscall
    ud2
fail:
    movl $60, %eax
    movl $99, %edi
    syscall
    ud2
.section .rodata
child_text: .ascii "child\n"
parent_text: .ascii "parent ok\n"
pipe_data: .ascii "pipe"
file_data: .ascii "disk"
path: .asciz "/native.txt"
.align 8
delay: .quad 0, 1000000
.data
.align 8
usr_action: .quad usr_handler, 0x4000000, restorer, 0
segv_action: .quad segv_handler, 0x4000004, restorer, 0
.bss
.align 8
delivered: .skip 8
rejected: .skip 8
status: .skip 8
pipe_fds: .skip 8
buffer: .skip 32
.section .note.GNU-stack,"",@progbits

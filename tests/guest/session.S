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
    /* Dirty hardware FP after the action syscall; no old Cpu.state image
     * contains these values when getpid/kill use the deferred path. */
    call set_fp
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
    call verify_fp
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
    call set_fp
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
    call verify_fp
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
    call verify_fp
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
    /* Linux ucontext.mcontext.fpregs points to the public FXSAVE image. */
    movq 224(%rdx), %rax
    movl $81, %edi
    cmpl $0x12345678, 160(%rax)
    jne fail_fp
    movl $82, %edi
    cmpl $0x87654321, 400(%rax)
    jne fail_fp
    movl $83, %edi
    cmpl $0x3f80, 24(%rax)
    jne fail_fp
    movl $84, %edi
    cmpw $0x3fff, 40(%rax)
    jne fail_fp
    /* Clobber every tested bank in the handler; rt_sigreturn must restore it. */
    pxor %xmm0, %xmm0
    pxor %xmm15, %xmm15
    ldmxcsr handler_mxcsr(%rip)
    fninit
    fldz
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
set_fp:
    movl $0x12345678, %eax
    movd %eax, %xmm0
    movl $0x87654321, %eax
    movd %eax, %xmm15
    ldmxcsr desired_mxcsr(%rip)
    fld1
    ret
verify_fp:
    movl $85, %edi
    movd %xmm0, %eax
    cmpl $0x12345678, %eax
    jne fail_fp
    movl $86, %edi
    movd %xmm15, %eax
    cmpl $0x87654321, %eax
    jne fail_fp
    movl $87, %edi
    stmxcsr observed_mxcsr(%rip)
    cmpl $0x3f80, observed_mxcsr(%rip)
    jne fail_fp
    movl $88, %edi
    fstpt observed_x87(%rip)
    cmpw $0x3fff, observed_x87+8(%rip)
    jne fail_fp
    movabsq $0x8000000000000000, %rax
    cmpq %rax, observed_x87(%rip)
    jne fail_fp
    ret
fail_fp:
    movl $60, %eax
    syscall
    ud2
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
.align 4
desired_mxcsr: .long 0x3f80
handler_mxcsr: .long 0x5f80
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
.align 16
observed_x87: .skip 16
observed_mxcsr: .skip 4
.section .note.GNU-stack,"",@progbits

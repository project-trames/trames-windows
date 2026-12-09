/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Actual Linux ELF: Runtime owns every syscall, signal, process and VFS byte. */
.text
.global _start
_start:
    cmpq $2, (%rsp)
    jne fail
    call scalar_instructions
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
    movl expected_fp15(%rip), %ecx
    cmpl %ecx, 400(%rax)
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
    movl %eax, expected_fp15(%rip)
    testl $0x02000000, scalar_basic(%rip)
    jz 1f
    pxor %xmm15, %xmm15
    aesenc %xmm15, %xmm15
    movl $0x63636363, expected_fp15(%rip)
1:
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
    cmpl expected_fp15(%rip), %eax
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

.text
/* Every optional instruction executes only when the guest actually advertises
 * it. Its numerical result is checked before the existing 1/20-worker process,
 * COW/fork and signal fixture. AES-computed XMM15 then survives those handoffs. */
scalar_instructions:
    movl $1, %eax
    cpuid
    movl %ecx, scalar_basic(%rip)
    movl $7, %eax
    xorl %ecx, %ecx
    cpuid
    movl %ebx, scalar_structured(%rip)
    movl $0x80000001, %eax
    cpuid
    movl %ecx, scalar_extended(%rip)
    movl %edx, scalar_ext_edx(%rip)
    testl $0x1, scalar_basic(%rip)
    jz .Lscalar_skip_0
    movl $100, scalar_stage(%rip)
    movups scalar_float(%rip), %xmm0
    haddps %xmm0, %xmm0
    movd %xmm0, %eax
    cmpl $0x40400000, %eax
    jne scalar_fail
.Lscalar_skip_0:
    testl $0x2, scalar_basic(%rip)
    jz .Lscalar_skip_1
    movl $101, scalar_stage(%rip)
    movl $3, %eax
    movd %eax, %xmm0
    movd %eax, %xmm1
    pclmulqdq $0, %xmm1, %xmm0
    movd %xmm0, %eax
    cmpl $5, %eax
    jne scalar_fail
.Lscalar_skip_1:
    testl $0x200, scalar_basic(%rip)
    jz .Lscalar_skip_2
    movl $102, scalar_stage(%rip)
    pcmpeqb %xmm0, %xmm0
    pabsb %xmm0, %xmm0
    movd %xmm0, %eax
    cmpl $0x01010101, %eax
    jne scalar_fail
.Lscalar_skip_2:
    testl $0x2000, scalar_basic(%rip)
    jz .Lscalar_skip_3
    movl $103, scalar_stage(%rip)
    leaq scalar_wide(%rip), %rdi
    xorl %eax, %eax
    xorl %edx, %edx
    movl $1, %ebx
    movl $2, %ecx
    lock cmpxchg16b (%rdi)
    jne scalar_fail
    cmpq $1, (%rdi)
    jne scalar_fail
    cmpq $2, 8(%rdi)
    jne scalar_fail
.Lscalar_skip_3:
    testl $0x80000, scalar_basic(%rip)
    jz .Lscalar_skip_4
    movl $104, scalar_stage(%rip)
    movl $42, %eax
    movd %eax, %xmm0
    movl $3, %eax
    movd %eax, %xmm1
    pmulld %xmm1, %xmm0
    movd %xmm0, %eax
    cmpl $126, %eax
    jne scalar_fail
.Lscalar_skip_4:
    testl $0x100000, scalar_basic(%rip)
    jz .Lscalar_skip_5
    movl $105, scalar_stage(%rip)
    movl $0x12345678, %eax
    xorl %edx, %edx
    crc32l %eax, %edx
    cmpl $0xfa745634, %edx
    jne scalar_fail
.Lscalar_skip_5:
    testl $0x400000, scalar_basic(%rip)
    jz .Lscalar_skip_6
    movl $106, scalar_stage(%rip)
    movbel scalar_word(%rip), %eax
    cmpl $0x78563412, %eax
    jne scalar_fail
.Lscalar_skip_6:
    testl $0x800000, scalar_basic(%rip)
    jz .Lscalar_skip_7
    movl $107, scalar_stage(%rip)
    movl $0x55ff, %eax
    popcntl %eax, %eax
    cmpl $12, %eax
    jne scalar_fail
.Lscalar_skip_7:
    testl $0x2000000, scalar_basic(%rip)
    jz .Lscalar_skip_8
    movl $108, scalar_stage(%rip)
    pxor %xmm0, %xmm0
    aesenc %xmm0, %xmm0
    movd %xmm0, %eax
    cmpl $0x63636363, %eax
    jne scalar_fail
.Lscalar_skip_8:
    testl $0x40000000, scalar_basic(%rip)
    jz .Lscalar_skip_9
    movl $109, scalar_stage(%rip)
    movl $32, %edi
1:
    rdrand %eax
    jc 2f
    decl %edi
    jnz 1b
    jmp scalar_fail
2:
.Lscalar_skip_9:
    testl $0x8, scalar_structured(%rip)
    jz .Lscalar_skip_10
    movl $110, scalar_stage(%rip)
    movl $0xf0, %eax
    movl $0x55, %edx
    andnl %edx, %eax, %ecx
    cmpl $5, %ecx
    jne scalar_fail
.Lscalar_skip_10:
    testl $0x100, scalar_structured(%rip)
    jz .Lscalar_skip_11
    movl $111, scalar_stage(%rip)
    movl $3, %eax
    movl $10, %edx
    pdepl %edx, %eax, %ecx
    cmpl $10, %ecx
    jne scalar_fail
.Lscalar_skip_11:
    testl $0x80000, scalar_structured(%rip)
    jz .Lscalar_skip_12
    movl $112, scalar_stage(%rip)
    xorl %eax, %eax
    movl $2, %edx
    adcxl %edx, %eax
    adoxl %edx, %eax
    cmpl $4, %eax
    jne scalar_fail
.Lscalar_skip_12:
    testl $0x1, scalar_extended(%rip)
    jz .Lscalar_skip_13
    movl $113, scalar_stage(%rip)
    movb $0x45, %ah
    sahf
    lahf
    andb $0xd5, %ah
    cmpb $0x45, %ah
    jne scalar_fail
.Lscalar_skip_13:
    testl $0x20, scalar_extended(%rip)
    jz .Lscalar_skip_14
    movl $114, scalar_stage(%rip)
    movl $1, %eax
    lzcntl %eax, %eax
    cmpl $31, %eax
    jne scalar_fail
.Lscalar_skip_14:
    testl $0x8000000, scalar_ext_edx(%rip)
    jz .Lscalar_skip_15
    movl $115, scalar_stage(%rip)
    rdtscp
    cmpl $20, %ecx
    jae scalar_fail
.Lscalar_skip_15:
    ret
scalar_fail:
    movl scalar_stage(%rip), %edi
    movl $60, %eax
    syscall
    ud2
.section .rodata
.align 16
scalar_float: .float 1.0, 2.0, 3.0, 4.0
scalar_word: .long 0x12345678
.bss
.align 16
scalar_wide: .skip 16
scalar_basic: .skip 4
scalar_structured: .skip 4
scalar_extended: .skip 4
scalar_ext_edx: .skip 4
scalar_stage: .skip 4
expected_fp15: .skip 4

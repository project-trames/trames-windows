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
    call avx_signal_check
    /* Clobber every tested bank in the handler; rt_sigreturn must restore it. */
    call avx_clobber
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
    call avx_seed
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
    call avx_verify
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
    testl $0x04000000, %ecx
    jz .Lno_xgetbv
    movl $121, scalar_stage(%rip)
    xorl %ecx, %ecx
    xgetbv
    cmpl $7, %eax
    jne scalar_fail
    testl %edx, %edx
    jne scalar_fail
.Lno_xgetbv:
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
    testl $0x20, scalar_structured(%rip)
    jz .Lscalar_skip_16
    movl $116, scalar_stage(%rip)
    vmovdqu avx_numbers(%rip), %ymm0
    vpaddd %ymm0, %ymm0, %ymm0
    vmovdqu %ymm0, avx_observed(%rip)
    leaq avx_doubled(%rip), %r8
    call avx_check_vector
.Lscalar_skip_16:
    testl $0x1000, scalar_basic(%rip)
    jz .Lscalar_skip_17
    movl $117, scalar_stage(%rip)
    vmovups avx_ones(%rip), %ymm0
    vmovups avx_twos(%rip), %ymm1
    vmovups avx_threes(%rip), %ymm2
    vfmadd132ps %ymm1, %ymm2, %ymm0
    vmovdqu %ymm0, avx_observed(%rip)
    leaq avx_fives(%rip), %r8
    call avx_check_vector
.Lscalar_skip_17:
    testl $0x20000000, scalar_basic(%rip)
    jz .Lscalar_skip_18
    movl $118, scalar_stage(%rip)
    vmovups avx_ones(%rip), %ymm0
    vcvtps2ph $0, %ymm0, %xmm1
    vcvtph2ps %xmm1, %ymm2
    vcmpps $0, %ymm0, %ymm2, %ymm3
    vmovmskps %ymm3, %eax
    cmpl $255, %eax
    jne scalar_fail
.Lscalar_skip_18:
    call avx_guest_xsave_roundtrip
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

.text
avx_check_vector:
    leaq avx_observed(%rip), %r9
    movl $4, %r10d
1:
    movq (%r8), %rax
    cmpq %rax, (%r9)
    jne scalar_fail
    addq $8, %r8
    addq $8, %r9
    decl %r10d
    jnz 1b
    ret
avx_seed:
    testl $0x10000000, scalar_basic(%rip)
    jz .Lavx_seed_return
    vinsertf128 $1, avx_patterns+16(%rip), %ymm0, %ymm0
    vmovdqu avx_patterns+32(%rip), %ymm1
    vmovdqu avx_patterns+64(%rip), %ymm2
    vmovdqu avx_patterns+96(%rip), %ymm3
    vmovdqu avx_patterns+128(%rip), %ymm4
    vmovdqu avx_patterns+160(%rip), %ymm5
    vmovdqu avx_patterns+192(%rip), %ymm6
    vmovdqu avx_patterns+224(%rip), %ymm7
    vmovdqu avx_patterns+256(%rip), %ymm8
    vmovdqu avx_patterns+288(%rip), %ymm9
    vmovdqu avx_patterns+320(%rip), %ymm10
    vmovdqu avx_patterns+352(%rip), %ymm11
    vmovdqu avx_patterns+384(%rip), %ymm12
    vmovdqu avx_patterns+416(%rip), %ymm13
    vmovdqu avx_patterns+448(%rip), %ymm14
    vinsertf128 $1, avx_patterns+496(%rip), %ymm15, %ymm15
.Lavx_seed_return:
    ret
avx_signal_check:
    testl $0x10000000, scalar_basic(%rip)
    jz .Lavx_signal_return
    movl $119, %edi
    testq $1, (%rdx)
    jz fail_fp
    cmpl $0x46505853, 464(%rax)
    jne fail_fp
    cmpl $836, 468(%rax)
    jne fail_fp
    cmpq $7, 472(%rax)
    jne fail_fp
    cmpl $832, 480(%rax)
    jne fail_fp
    cmpq $7, 512(%rax)
    jne fail_fp
    cmpq $0, 520(%rax)
    jne fail_fp
    cmpl $0x46505845, 832(%rax)
    jne fail_fp
    movq avx_patterns+16(%rip), %r8
    cmpq %r8, 576(%rax)
    jne fail_fp
    movq avx_patterns+24(%rip), %r8
    cmpq %r8, 584(%rax)
    jne fail_fp
    movq avx_patterns+48(%rip), %r8
    cmpq %r8, 592(%rax)
    jne fail_fp
    movq avx_patterns+56(%rip), %r8
    cmpq %r8, 600(%rax)
    jne fail_fp
    movq avx_patterns+80(%rip), %r8
    cmpq %r8, 608(%rax)
    jne fail_fp
    movq avx_patterns+88(%rip), %r8
    cmpq %r8, 616(%rax)
    jne fail_fp
    movq avx_patterns+112(%rip), %r8
    cmpq %r8, 624(%rax)
    jne fail_fp
    movq avx_patterns+120(%rip), %r8
    cmpq %r8, 632(%rax)
    jne fail_fp
    movq avx_patterns+144(%rip), %r8
    cmpq %r8, 640(%rax)
    jne fail_fp
    movq avx_patterns+152(%rip), %r8
    cmpq %r8, 648(%rax)
    jne fail_fp
    movq avx_patterns+176(%rip), %r8
    cmpq %r8, 656(%rax)
    jne fail_fp
    movq avx_patterns+184(%rip), %r8
    cmpq %r8, 664(%rax)
    jne fail_fp
    movq avx_patterns+208(%rip), %r8
    cmpq %r8, 672(%rax)
    jne fail_fp
    movq avx_patterns+216(%rip), %r8
    cmpq %r8, 680(%rax)
    jne fail_fp
    movq avx_patterns+240(%rip), %r8
    cmpq %r8, 688(%rax)
    jne fail_fp
    movq avx_patterns+248(%rip), %r8
    cmpq %r8, 696(%rax)
    jne fail_fp
    movq avx_patterns+272(%rip), %r8
    cmpq %r8, 704(%rax)
    jne fail_fp
    movq avx_patterns+280(%rip), %r8
    cmpq %r8, 712(%rax)
    jne fail_fp
    movq avx_patterns+304(%rip), %r8
    cmpq %r8, 720(%rax)
    jne fail_fp
    movq avx_patterns+312(%rip), %r8
    cmpq %r8, 728(%rax)
    jne fail_fp
    movq avx_patterns+336(%rip), %r8
    cmpq %r8, 736(%rax)
    jne fail_fp
    movq avx_patterns+344(%rip), %r8
    cmpq %r8, 744(%rax)
    jne fail_fp
    movq avx_patterns+368(%rip), %r8
    cmpq %r8, 752(%rax)
    jne fail_fp
    movq avx_patterns+376(%rip), %r8
    cmpq %r8, 760(%rax)
    jne fail_fp
    movq avx_patterns+400(%rip), %r8
    cmpq %r8, 768(%rax)
    jne fail_fp
    movq avx_patterns+408(%rip), %r8
    cmpq %r8, 776(%rax)
    jne fail_fp
    movq avx_patterns+432(%rip), %r8
    cmpq %r8, 784(%rax)
    jne fail_fp
    movq avx_patterns+440(%rip), %r8
    cmpq %r8, 792(%rax)
    jne fail_fp
    movq avx_patterns+464(%rip), %r8
    cmpq %r8, 800(%rax)
    jne fail_fp
    movq avx_patterns+472(%rip), %r8
    cmpq %r8, 808(%rax)
    jne fail_fp
    movq avx_patterns+496(%rip), %r8
    cmpq %r8, 816(%rax)
    jne fail_fp
    movq avx_patterns+504(%rip), %r8
    cmpq %r8, 824(%rax)
    jne fail_fp
.Lavx_signal_return:
    ret
avx_clobber:
    testl $0x10000000, scalar_basic(%rip)
    jz 1f
    vzeroall
    ret
1:
    pxor %xmm0, %xmm0
    pxor %xmm15, %xmm15
    ret
avx_verify:
    testl $0x10000000, scalar_basic(%rip)
    jz .Lavx_verify_return
    movl $120, %edi
    vmovdqu %ymm0, avx_observed+0(%rip)
    vmovdqu %ymm1, avx_observed+32(%rip)
    vmovdqu %ymm2, avx_observed+64(%rip)
    vmovdqu %ymm3, avx_observed+96(%rip)
    vmovdqu %ymm4, avx_observed+128(%rip)
    vmovdqu %ymm5, avx_observed+160(%rip)
    vmovdqu %ymm6, avx_observed+192(%rip)
    vmovdqu %ymm7, avx_observed+224(%rip)
    vmovdqu %ymm8, avx_observed+256(%rip)
    vmovdqu %ymm9, avx_observed+288(%rip)
    vmovdqu %ymm10, avx_observed+320(%rip)
    vmovdqu %ymm11, avx_observed+352(%rip)
    vmovdqu %ymm12, avx_observed+384(%rip)
    vmovdqu %ymm13, avx_observed+416(%rip)
    vmovdqu %ymm14, avx_observed+448(%rip)
    vmovdqu %ymm15, avx_observed+480(%rip)
    movq avx_patterns+16(%rip), %rax
    cmpq %rax, avx_observed+16(%rip)
    jne fail_fp
    movq avx_patterns+24(%rip), %rax
    cmpq %rax, avx_observed+24(%rip)
    jne fail_fp
    movq avx_patterns+32(%rip), %rax
    cmpq %rax, avx_observed+32(%rip)
    jne fail_fp
    movq avx_patterns+40(%rip), %rax
    cmpq %rax, avx_observed+40(%rip)
    jne fail_fp
    movq avx_patterns+48(%rip), %rax
    cmpq %rax, avx_observed+48(%rip)
    jne fail_fp
    movq avx_patterns+56(%rip), %rax
    cmpq %rax, avx_observed+56(%rip)
    jne fail_fp
    movq avx_patterns+64(%rip), %rax
    cmpq %rax, avx_observed+64(%rip)
    jne fail_fp
    movq avx_patterns+72(%rip), %rax
    cmpq %rax, avx_observed+72(%rip)
    jne fail_fp
    movq avx_patterns+80(%rip), %rax
    cmpq %rax, avx_observed+80(%rip)
    jne fail_fp
    movq avx_patterns+88(%rip), %rax
    cmpq %rax, avx_observed+88(%rip)
    jne fail_fp
    movq avx_patterns+96(%rip), %rax
    cmpq %rax, avx_observed+96(%rip)
    jne fail_fp
    movq avx_patterns+104(%rip), %rax
    cmpq %rax, avx_observed+104(%rip)
    jne fail_fp
    movq avx_patterns+112(%rip), %rax
    cmpq %rax, avx_observed+112(%rip)
    jne fail_fp
    movq avx_patterns+120(%rip), %rax
    cmpq %rax, avx_observed+120(%rip)
    jne fail_fp
    movq avx_patterns+128(%rip), %rax
    cmpq %rax, avx_observed+128(%rip)
    jne fail_fp
    movq avx_patterns+136(%rip), %rax
    cmpq %rax, avx_observed+136(%rip)
    jne fail_fp
    movq avx_patterns+144(%rip), %rax
    cmpq %rax, avx_observed+144(%rip)
    jne fail_fp
    movq avx_patterns+152(%rip), %rax
    cmpq %rax, avx_observed+152(%rip)
    jne fail_fp
    movq avx_patterns+160(%rip), %rax
    cmpq %rax, avx_observed+160(%rip)
    jne fail_fp
    movq avx_patterns+168(%rip), %rax
    cmpq %rax, avx_observed+168(%rip)
    jne fail_fp
    movq avx_patterns+176(%rip), %rax
    cmpq %rax, avx_observed+176(%rip)
    jne fail_fp
    movq avx_patterns+184(%rip), %rax
    cmpq %rax, avx_observed+184(%rip)
    jne fail_fp
    movq avx_patterns+192(%rip), %rax
    cmpq %rax, avx_observed+192(%rip)
    jne fail_fp
    movq avx_patterns+200(%rip), %rax
    cmpq %rax, avx_observed+200(%rip)
    jne fail_fp
    movq avx_patterns+208(%rip), %rax
    cmpq %rax, avx_observed+208(%rip)
    jne fail_fp
    movq avx_patterns+216(%rip), %rax
    cmpq %rax, avx_observed+216(%rip)
    jne fail_fp
    movq avx_patterns+224(%rip), %rax
    cmpq %rax, avx_observed+224(%rip)
    jne fail_fp
    movq avx_patterns+232(%rip), %rax
    cmpq %rax, avx_observed+232(%rip)
    jne fail_fp
    movq avx_patterns+240(%rip), %rax
    cmpq %rax, avx_observed+240(%rip)
    jne fail_fp
    movq avx_patterns+248(%rip), %rax
    cmpq %rax, avx_observed+248(%rip)
    jne fail_fp
    movq avx_patterns+256(%rip), %rax
    cmpq %rax, avx_observed+256(%rip)
    jne fail_fp
    movq avx_patterns+264(%rip), %rax
    cmpq %rax, avx_observed+264(%rip)
    jne fail_fp
    movq avx_patterns+272(%rip), %rax
    cmpq %rax, avx_observed+272(%rip)
    jne fail_fp
    movq avx_patterns+280(%rip), %rax
    cmpq %rax, avx_observed+280(%rip)
    jne fail_fp
    movq avx_patterns+288(%rip), %rax
    cmpq %rax, avx_observed+288(%rip)
    jne fail_fp
    movq avx_patterns+296(%rip), %rax
    cmpq %rax, avx_observed+296(%rip)
    jne fail_fp
    movq avx_patterns+304(%rip), %rax
    cmpq %rax, avx_observed+304(%rip)
    jne fail_fp
    movq avx_patterns+312(%rip), %rax
    cmpq %rax, avx_observed+312(%rip)
    jne fail_fp
    movq avx_patterns+320(%rip), %rax
    cmpq %rax, avx_observed+320(%rip)
    jne fail_fp
    movq avx_patterns+328(%rip), %rax
    cmpq %rax, avx_observed+328(%rip)
    jne fail_fp
    movq avx_patterns+336(%rip), %rax
    cmpq %rax, avx_observed+336(%rip)
    jne fail_fp
    movq avx_patterns+344(%rip), %rax
    cmpq %rax, avx_observed+344(%rip)
    jne fail_fp
    movq avx_patterns+352(%rip), %rax
    cmpq %rax, avx_observed+352(%rip)
    jne fail_fp
    movq avx_patterns+360(%rip), %rax
    cmpq %rax, avx_observed+360(%rip)
    jne fail_fp
    movq avx_patterns+368(%rip), %rax
    cmpq %rax, avx_observed+368(%rip)
    jne fail_fp
    movq avx_patterns+376(%rip), %rax
    cmpq %rax, avx_observed+376(%rip)
    jne fail_fp
    movq avx_patterns+384(%rip), %rax
    cmpq %rax, avx_observed+384(%rip)
    jne fail_fp
    movq avx_patterns+392(%rip), %rax
    cmpq %rax, avx_observed+392(%rip)
    jne fail_fp
    movq avx_patterns+400(%rip), %rax
    cmpq %rax, avx_observed+400(%rip)
    jne fail_fp
    movq avx_patterns+408(%rip), %rax
    cmpq %rax, avx_observed+408(%rip)
    jne fail_fp
    movq avx_patterns+416(%rip), %rax
    cmpq %rax, avx_observed+416(%rip)
    jne fail_fp
    movq avx_patterns+424(%rip), %rax
    cmpq %rax, avx_observed+424(%rip)
    jne fail_fp
    movq avx_patterns+432(%rip), %rax
    cmpq %rax, avx_observed+432(%rip)
    jne fail_fp
    movq avx_patterns+440(%rip), %rax
    cmpq %rax, avx_observed+440(%rip)
    jne fail_fp
    movq avx_patterns+448(%rip), %rax
    cmpq %rax, avx_observed+448(%rip)
    jne fail_fp
    movq avx_patterns+456(%rip), %rax
    cmpq %rax, avx_observed+456(%rip)
    jne fail_fp
    movq avx_patterns+464(%rip), %rax
    cmpq %rax, avx_observed+464(%rip)
    jne fail_fp
    movq avx_patterns+472(%rip), %rax
    cmpq %rax, avx_observed+472(%rip)
    jne fail_fp
    movq avx_patterns+496(%rip), %rax
    cmpq %rax, avx_observed+496(%rip)
    jne fail_fp
    movq avx_patterns+504(%rip), %rax
    cmpq %rax, avx_observed+504(%rip)
    jne fail_fp
.Lavx_verify_return:
    ret
.section .rodata
.align 32
avx_numbers: .long 1,2,3,4,5,6,7,8
avx_doubled: .long 2,4,6,8,10,12,14,16
avx_ones: .float 1,1,1,1,1,1,1,1
avx_twos: .float 2,2,2,2,2,2,2,2
avx_threes: .float 3,3,3,3,3,3,3,3
avx_fives: .float 5,5,5,5,5,5,5,5
avx_patterns:
    .byte 0,7,14,21,28,35,42,49,56,63,70,77,84,91,98,105,112,119,126,133,140,147,154,161,168,175,182,189,196,203,210,217
    .byte 17,24,31,38,45,52,59,66,73,80,87,94,101,108,115,122,129,136,143,150,157,164,171,178,185,192,199,206,213,220,227,234
    .byte 34,41,48,55,62,69,76,83,90,97,104,111,118,125,132,139,146,153,160,167,174,181,188,195,202,209,216,223,230,237,244,251
    .byte 51,58,65,72,79,86,93,100,107,114,121,128,135,142,149,156,163,170,177,184,191,198,205,212,219,226,233,240,247,254,5,12
    .byte 68,75,82,89,96,103,110,117,124,131,138,145,152,159,166,173,180,187,194,201,208,215,222,229,236,243,250,1,8,15,22,29
    .byte 85,92,99,106,113,120,127,134,141,148,155,162,169,176,183,190,197,204,211,218,225,232,239,246,253,4,11,18,25,32,39,46
    .byte 102,109,116,123,130,137,144,151,158,165,172,179,186,193,200,207,214,221,228,235,242,249,0,7,14,21,28,35,42,49,56,63
    .byte 119,126,133,140,147,154,161,168,175,182,189,196,203,210,217,224,231,238,245,252,3,10,17,24,31,38,45,52,59,66,73,80
    .byte 136,143,150,157,164,171,178,185,192,199,206,213,220,227,234,241,248,255,6,13,20,27,34,41,48,55,62,69,76,83,90,97
    .byte 153,160,167,174,181,188,195,202,209,216,223,230,237,244,251,2,9,16,23,30,37,44,51,58,65,72,79,86,93,100,107,114
    .byte 170,177,184,191,198,205,212,219,226,233,240,247,254,5,12,19,26,33,40,47,54,61,68,75,82,89,96,103,110,117,124,131
    .byte 187,194,201,208,215,222,229,236,243,250,1,8,15,22,29,36,43,50,57,64,71,78,85,92,99,106,113,120,127,134,141,148
    .byte 204,211,218,225,232,239,246,253,4,11,18,25,32,39,46,53,60,67,74,81,88,95,102,109,116,123,130,137,144,151,158,165
    .byte 221,228,235,242,249,0,7,14,21,28,35,42,49,56,63,70,77,84,91,98,105,112,119,126,133,140,147,154,161,168,175,182
    .byte 238,245,252,3,10,17,24,31,38,45,52,59,66,73,80,87,94,101,108,115,122,129,136,143,150,157,164,171,178,185,192,199
    .byte 255,6,13,20,27,34,41,48,55,62,69,76,83,90,97,104,111,118,125,132,139,146,153,160,167,174,181,188,195,202,209,216
.bss
.align 32
avx_observed: .skip 512

.text
avx_guest_xsave_roundtrip:
    testl $0x04000000, scalar_basic(%rip)
    jz .Lguest_xsave_return
    call set_fp
    movl $7, %eax
    xorl %edx, %edx
    xsave64 avx_guest_xsave(%rip)
    movl $122, scalar_stage(%rip)
    cmpq $7, avx_guest_xsave+512(%rip)
    jne scalar_fail
    cmpq $0, avx_guest_xsave+520(%rip)
    jne scalar_fail
    movq avx_patterns+16(%rip), %rax
    cmpq %rax, avx_guest_xsave+576(%rip)
    jne scalar_fail
    movq avx_patterns+24(%rip), %rax
    cmpq %rax, avx_guest_xsave+584(%rip)
    jne scalar_fail
    movq avx_patterns+48(%rip), %rax
    cmpq %rax, avx_guest_xsave+592(%rip)
    jne scalar_fail
    movq avx_patterns+56(%rip), %rax
    cmpq %rax, avx_guest_xsave+600(%rip)
    jne scalar_fail
    movq avx_patterns+80(%rip), %rax
    cmpq %rax, avx_guest_xsave+608(%rip)
    jne scalar_fail
    movq avx_patterns+88(%rip), %rax
    cmpq %rax, avx_guest_xsave+616(%rip)
    jne scalar_fail
    movq avx_patterns+112(%rip), %rax
    cmpq %rax, avx_guest_xsave+624(%rip)
    jne scalar_fail
    movq avx_patterns+120(%rip), %rax
    cmpq %rax, avx_guest_xsave+632(%rip)
    jne scalar_fail
    movq avx_patterns+144(%rip), %rax
    cmpq %rax, avx_guest_xsave+640(%rip)
    jne scalar_fail
    movq avx_patterns+152(%rip), %rax
    cmpq %rax, avx_guest_xsave+648(%rip)
    jne scalar_fail
    movq avx_patterns+176(%rip), %rax
    cmpq %rax, avx_guest_xsave+656(%rip)
    jne scalar_fail
    movq avx_patterns+184(%rip), %rax
    cmpq %rax, avx_guest_xsave+664(%rip)
    jne scalar_fail
    movq avx_patterns+208(%rip), %rax
    cmpq %rax, avx_guest_xsave+672(%rip)
    jne scalar_fail
    movq avx_patterns+216(%rip), %rax
    cmpq %rax, avx_guest_xsave+680(%rip)
    jne scalar_fail
    movq avx_patterns+240(%rip), %rax
    cmpq %rax, avx_guest_xsave+688(%rip)
    jne scalar_fail
    movq avx_patterns+248(%rip), %rax
    cmpq %rax, avx_guest_xsave+696(%rip)
    jne scalar_fail
    movq avx_patterns+272(%rip), %rax
    cmpq %rax, avx_guest_xsave+704(%rip)
    jne scalar_fail
    movq avx_patterns+280(%rip), %rax
    cmpq %rax, avx_guest_xsave+712(%rip)
    jne scalar_fail
    movq avx_patterns+304(%rip), %rax
    cmpq %rax, avx_guest_xsave+720(%rip)
    jne scalar_fail
    movq avx_patterns+312(%rip), %rax
    cmpq %rax, avx_guest_xsave+728(%rip)
    jne scalar_fail
    movq avx_patterns+336(%rip), %rax
    cmpq %rax, avx_guest_xsave+736(%rip)
    jne scalar_fail
    movq avx_patterns+344(%rip), %rax
    cmpq %rax, avx_guest_xsave+744(%rip)
    jne scalar_fail
    movq avx_patterns+368(%rip), %rax
    cmpq %rax, avx_guest_xsave+752(%rip)
    jne scalar_fail
    movq avx_patterns+376(%rip), %rax
    cmpq %rax, avx_guest_xsave+760(%rip)
    jne scalar_fail
    movq avx_patterns+400(%rip), %rax
    cmpq %rax, avx_guest_xsave+768(%rip)
    jne scalar_fail
    movq avx_patterns+408(%rip), %rax
    cmpq %rax, avx_guest_xsave+776(%rip)
    jne scalar_fail
    movq avx_patterns+432(%rip), %rax
    cmpq %rax, avx_guest_xsave+784(%rip)
    jne scalar_fail
    movq avx_patterns+440(%rip), %rax
    cmpq %rax, avx_guest_xsave+792(%rip)
    jne scalar_fail
    movq avx_patterns+464(%rip), %rax
    cmpq %rax, avx_guest_xsave+800(%rip)
    jne scalar_fail
    movq avx_patterns+472(%rip), %rax
    cmpq %rax, avx_guest_xsave+808(%rip)
    jne scalar_fail
    movq avx_patterns+496(%rip), %rax
    cmpq %rax, avx_guest_xsave+816(%rip)
    jne scalar_fail
    movq avx_patterns+504(%rip), %rax
    cmpq %rax, avx_guest_xsave+824(%rip)
    jne scalar_fail
    call avx_clobber
    fninit
    ldmxcsr handler_mxcsr(%rip)
    movl $7, %eax
    xorl %edx, %edx
    xrstor64 avx_guest_xsave(%rip)
    call verify_fp
    /* Standard XRSTOR initializes lanes with BV=0 but still loads MXCSR.
     * Cross a mandatory full-state arch_prctl boundary before checking it. */
    movq $0, avx_guest_xsave+512(%rip)
    movl $0x3fc0, avx_guest_xsave+24(%rip)
    movl $7, %eax
    xorl %edx, %edx
    xrstor64 avx_guest_xsave(%rip)
    movl $158, %eax
    movl $0x1003, %edi
    leaq avx_fs(%rip), %rsi
    syscall
    testq %rax, %rax
    jne scalar_fail
    movl $124, scalar_stage(%rip)
    stmxcsr observed_mxcsr(%rip)
    cmpl $0x3fc0, observed_mxcsr(%rip)
    jne scalar_fail
    vmovdqu %ymm0, avx_observed+0(%rip)
    vmovdqu %ymm1, avx_observed+32(%rip)
    vmovdqu %ymm2, avx_observed+64(%rip)
    vmovdqu %ymm3, avx_observed+96(%rip)
    vmovdqu %ymm4, avx_observed+128(%rip)
    vmovdqu %ymm5, avx_observed+160(%rip)
    vmovdqu %ymm6, avx_observed+192(%rip)
    vmovdqu %ymm7, avx_observed+224(%rip)
    vmovdqu %ymm8, avx_observed+256(%rip)
    vmovdqu %ymm9, avx_observed+288(%rip)
    vmovdqu %ymm10, avx_observed+320(%rip)
    vmovdqu %ymm11, avx_observed+352(%rip)
    vmovdqu %ymm12, avx_observed+384(%rip)
    vmovdqu %ymm13, avx_observed+416(%rip)
    vmovdqu %ymm14, avx_observed+448(%rip)
    vmovdqu %ymm15, avx_observed+480(%rip)
    leaq avx_observed(%rip), %r8
    movl $64, %r9d
1:
    cmpq $0, (%r8)
    jne scalar_fail
    addq $8, %r8
    decl %r9d
    jnz 1b
.Lguest_xsave_return:
    ret
.bss
.align 64
avx_guest_xsave: .skip 832
avx_fs: .skip 8

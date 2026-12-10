/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Twenty Linux threads: two mapping callers, one synchronous fault checker,
 * and seventeen peers retaining every GPR and all sixteen YMM registers. */
.set ROUNDS, 4000
.text
.global _start
_start:
    movl $13, %eax
    movl $11, %edi
    leaq action(%rip), %rsi
    xorl %edx, %edx
    movl $8, %r10d
    syscall
    testq %rax, %rax
    jne fail
    movl $9, %eax
    xorl %edi, %edi
    movl $2097152, %esi
    movl $3, %edx
    movl $0x22, %r10d
    movq $-1, %r8
    xorl %r9d, %r9d
    syscall
    testq %rax, %rax
    js fail
    movq %rax, target(%rip)
    movq $1, (%rax)
    movq $1, 4096(%rax)
    movl $1, %r12d
clone_next:
    leaq stacks(%rip), %rsi
    movq %r12, %rax
    shlq $16, %rax
    addq %rax, %rsi
    movl $56, %eax
    movl $0x50f00, %edi
    xorl %edx, %edx
    xorl %r10d, %r10d
    xorl %r8d, %r8d
    syscall
    testq %rax, %rax
    js fail
    jz child
    incl %r12d
    cmpl $20, %r12d
    jne clone_next
wait_ready:
    pause
    cmpl $19, ready(%rip)
    jne wait_ready
    movl $ROUNDS, %r13d
primary:
    movq target(%rip), %rdi
    movl $4096, %esi
    testl $1, %r13d
    jz revoke_map
    movl $2, expected_code(%rip)
    movl $10, %eax
    movl $1, %edx
    jmp revoke
revoke_map:
    movl $1, expected_code(%rip)
    movl $11, %eax
revoke:
    syscall
    testq %rax, %rax
    jne fail
    movl $1, phase(%rip)
wait_fault:
    pause
    cmpl $2, phase(%rip)
    jne wait_fault
    /* The peer acknowledged its SIGSEGV, so it cannot touch the old page. */
    movl $0, phase(%rip)
wait_fault_reset:
    pause
    cmpl $0, ack(%rip)
    jne wait_fault_reset
    testl $1, %r13d
    jnz restore_protection
    movl $9, %eax
    movq target(%rip), %rdi
    movl $4096, %esi
    movl $3, %edx
    /* The unmapped hint is free. Avoid MAP_FIXED's deliberately joined path. */
    movl $0x22, %r10d
    movq $-1, %r8
    xorl %r9d, %r9d
    syscall
    cmpq target(%rip), %rax
    jne fail
    jmp check_zero
restore_protection:
    movl $10, %eax
    movq target(%rip), %rdi
    movl $4096, %esi
    movl $3, %edx
    syscall
    testq %rax, %rax
    jne fail
    movl $28, %eax
    movl $4, %edx
    syscall
    testq %rax, %rax
    jne fail
    movq target(%rip), %rax
check_zero:
    cmpq $0, (%rax)
    jne fail
    movq $1, (%rax)
    decl %r13d
    jne primary
    movl $1, fault_stop(%rip)
    lock incl maps_done(%rip)
wait_finished:
    pause
    cmpl $19, finished(%rip)
    jne wait_finished
    cmpl $ROUNDS, faults(%rip)
    jne fail
    cmpq $0, progress(%rip)
    je fail
    movl $1, %eax
    movl $1, %edi
    leaq passed(%rip), %rsi
    movl $passed_end-passed, %edx
    syscall
    xorl %edi, %edi
    movl $231, %eax
    syscall
child:
    cmpl $1, %r12d
    je secondary_start
    cmpl $2, %r12d
    je fault_start
    vmovdqu pattern(%rip), %ymm0
    vmovdqu pattern(%rip), %ymm1
    vmovdqu pattern(%rip), %ymm2
    vmovdqu pattern(%rip), %ymm3
    vmovdqu pattern(%rip), %ymm4
    vmovdqu pattern(%rip), %ymm5
    vmovdqu pattern(%rip), %ymm6
    vmovdqu pattern(%rip), %ymm7
    vmovdqu pattern(%rip), %ymm8
    vmovdqu pattern(%rip), %ymm9
    vmovdqu pattern(%rip), %ymm10
    vmovdqu pattern(%rip), %ymm11
    vmovdqu pattern(%rip), %ymm12
    vmovdqu pattern(%rip), %ymm13
    vmovdqu pattern(%rip), %ymm14
    vmovdqu pattern(%rip), %ymm15
    movq $305397760, %rax
    movq $305397761, %rbx
    movq $305397762, %rcx
    movq $305397763, %rdx
    movq $305397764, %rsi
    movq $305397765, %rdi
    movq $305397766, %rbp
    movq $305397767, %rsp
    movq $305397768, %r8
    movq $305397769, %r9
    movq $305397770, %r10
    movq $305397771, %r11
    movq $305397772, %r12
    movq $305397773, %r13
    movq $305397774, %r14
    movq $305397775, %r15
    lock incl ready(%rip)
canary_loop:
    incq progress(%rip)
    cmpl $2, maps_done(%rip)
    jne canary_loop
    cmpq $305397760, %rax
    jne corrupt
    cmpq $305397761, %rbx
    jne corrupt
    cmpq $305397762, %rcx
    jne corrupt
    cmpq $305397763, %rdx
    jne corrupt
    cmpq $305397764, %rsi
    jne corrupt
    cmpq $305397765, %rdi
    jne corrupt
    cmpq $305397766, %rbp
    jne corrupt
    cmpq $305397767, %rsp
    jne corrupt
    cmpq $305397768, %r8
    jne corrupt
    cmpq $305397769, %r9
    jne corrupt
    cmpq $305397770, %r10
    jne corrupt
    cmpq $305397771, %r11
    jne corrupt
    cmpq $305397772, %r12
    jne corrupt
    cmpq $305397773, %r13
    jne corrupt
    cmpq $305397774, %r14
    jne corrupt
    cmpq $305397775, %r15
    jne corrupt
    vxorps pattern(%rip), %ymm0, %ymm0
    vptest %ymm0, %ymm0
    jnz corrupt
    vxorps pattern(%rip), %ymm1, %ymm1
    vptest %ymm1, %ymm1
    jnz corrupt
    vxorps pattern(%rip), %ymm2, %ymm2
    vptest %ymm2, %ymm2
    jnz corrupt
    vxorps pattern(%rip), %ymm3, %ymm3
    vptest %ymm3, %ymm3
    jnz corrupt
    vxorps pattern(%rip), %ymm4, %ymm4
    vptest %ymm4, %ymm4
    jnz corrupt
    vxorps pattern(%rip), %ymm5, %ymm5
    vptest %ymm5, %ymm5
    jnz corrupt
    vxorps pattern(%rip), %ymm6, %ymm6
    vptest %ymm6, %ymm6
    jnz corrupt
    vxorps pattern(%rip), %ymm7, %ymm7
    vptest %ymm7, %ymm7
    jnz corrupt
    vxorps pattern(%rip), %ymm8, %ymm8
    vptest %ymm8, %ymm8
    jnz corrupt
    vxorps pattern(%rip), %ymm9, %ymm9
    vptest %ymm9, %ymm9
    jnz corrupt
    vxorps pattern(%rip), %ymm10, %ymm10
    vptest %ymm10, %ymm10
    jnz corrupt
    vxorps pattern(%rip), %ymm11, %ymm11
    vptest %ymm11, %ymm11
    jnz corrupt
    vxorps pattern(%rip), %ymm12, %ymm12
    vptest %ymm12, %ymm12
    jnz corrupt
    vxorps pattern(%rip), %ymm13, %ymm13
    vptest %ymm13, %ymm13
    jnz corrupt
    vxorps pattern(%rip), %ymm14, %ymm14
    vptest %ymm14, %ymm14
    jnz corrupt
    vxorps pattern(%rip), %ymm15, %ymm15
    vptest %ymm15, %ymm15
    jnz corrupt
    jmp thread_done
secondary_start:
    lock incl ready(%rip)
secondary_ready:
    pause
    cmpl $19, ready(%rip)
    jne secondary_ready
    movl $ROUNDS, %r13d
secondary:
    movl $10, %eax
    movq target(%rip), %rdi
    addq $4096, %rdi
    movl $4096, %esi
    movl $1, %edx
    syscall
    testq %rax, %rax
    jne fail
    movl $10, %eax
    movl $3, %edx
    syscall
    testq %rax, %rax
    jne fail
    movq target(%rip), %rax
    incq 4096(%rax)
    decl %r13d
    jne secondary
    lock incl maps_done(%rip)
    jmp thread_done
fault_start:
    lock incl ready(%rip)
fault_wait:
    pause
    cmpl $1, fault_stop(%rip)
    je thread_done
    cmpl $1, phase(%rip)
    jne fault_wait
    movq target(%rip), %rax
fault_instruction:
    movq $7, (%rax)
    jmp fail
fault_recovered:
    movl $1, ack(%rip)
    movl $2, phase(%rip)
fault_reset:
    pause
    cmpl $0, phase(%rip)
    jne fault_reset
    movl $0, ack(%rip)
    jmp fault_wait
segv_handler:
    cmpl $11, %edi
    jne fail
    movl expected_code(%rip), %eax
    cmpl %eax, 8(%rsi)
    jne fail
    movq target(%rip), %rax
    cmpq %rax, 16(%rsi)
    jne fail
    cmpq $14, 200(%rdx)
    jne fail
    leaq fault_instruction(%rip), %rax
    cmpq %rax, 168(%rdx)
    jne fail
    leaq fault_recovered(%rip), %rax
    movq %rax, 168(%rdx)
    incl faults(%rip)
    ret
restorer:
    movl $15, %eax
    syscall
    ud2
thread_done:
    lock incl finished(%rip)
    xorl %edi, %edi
    movl $60, %eax
    syscall
    ud2
corrupt:
    movl $98, %edi
    jmp failed
fail:
    movl $97, %edi
failed:
    movl $231, %eax
    syscall
    ud2
.section .rodata
.balign 32
pattern: .quad 0x0123456789abcdef, 0xfedcba9876543210
         .quad 0x9876543210abcdef, 0xdeadbeef76543210
action: .quad segv_handler, 0x04000004, restorer, 0
passed: .ascii "MM_STRESS threads=20 faults=4000 canaries=17 gpr=16 ymm=16 PASS\n"
passed_end:
.bss
.balign 64
target: .skip 8
ready: .skip 4
finished: .skip 4
maps_done: .skip 4
phase: .skip 4
ack: .skip 4
fault_stop: .skip 4
expected_code: .skip 4
faults: .skip 4
progress: .skip 8
.balign 4096
stacks: .skip 1310720
.section .note.GNU-stack,"",@progbits

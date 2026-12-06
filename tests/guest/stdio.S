// Native Linux ABI stdin readiness, binary streams, backpressure and final drain.
.global _start
.text
_start:
    mov $1,%eax
    mov $1,%edi
    lea ready(%rip),%rsi
    mov $6,%edx
    syscall
    cmp $6,%rax
    jne fail
    mov $72,%eax
    xor %edi,%edi
    mov $4,%esi
    mov $2048,%edx
    syscall
    test %rax,%rax
    js fail
    xor %eax,%eax
    xor %edi,%edi
    lea buffer(%rip),%rsi
    mov $65536,%edx
    syscall
    cmp $-11,%rax
    jne fail
    mov $1,%eax
    mov $1,%edi
    lea blocked(%rip),%rsi
    mov $8,%edx
    syscall
    cmp $8,%rax
    jne fail
    mov $291,%eax
    xor %edi,%edi
    syscall
    test %rax,%rax
    js fail
    mov %eax,%ebx
    mov $233,%eax
    mov %ebx,%edi
    mov $1,%esi
    xor %edx,%edx
    lea event(%rip),%r10
    syscall
    test %rax,%rax
    js fail
    mov $232,%eax
    mov %ebx,%edi
    lea returned(%rip),%rsi
    mov $1,%edx
    mov $3000,%r10d
    syscall
    cmp $1,%rax
    jne fail
    movabs $0x1122334455667788,%rax
    cmp %rax,returned+4(%rip)
    jne fail
    mov $72,%eax
    xor %edi,%edi
    mov $4,%esi
    xor %edx,%edx
    syscall
    test %rax,%rax
    js fail
read_more:
    xor %eax,%eax
    xor %edi,%edi
    lea buffer(%rip),%rsi
    mov $65536,%edx
    syscall
    test %rax,%rax
    js fail
    jz flood
    mov %rax,%r13
    lea buffer(%rip),%r12
write_input:
    mov $1,%eax
    mov $1,%edi
    mov %r12,%rsi
    mov %r13,%rdx
    syscall
    test %rax,%rax
    jle fail
    add %rax,%r12
    sub %rax,%r13
    jnz write_input
    jmp read_more
flood:
    mov $256,%r14d
flood_page:
    lea pattern(%rip),%r12
    mov $4096,%r13d
write_page:
    mov $1,%eax
    mov $1,%edi
    mov %r12,%rsi
    mov %r13,%rdx
    syscall
    test %rax,%rax
    jle fail
    add %rax,%r12
    sub %rax,%r13
    jnz write_page
    dec %r14d
    jnz flood_page
    mov $1,%eax
    mov $2,%edi
    lea errors(%rip),%rsi
    mov $10,%edx
    syscall
    cmp $10,%rax
    jne fail
    mov $60,%eax
    xor %edi,%edi
    syscall
fail:
    mov $60,%eax
    mov $99,%edi
    syscall
.section .rodata
ready: .ascii "ready\n"
blocked: .ascii "blocked\n"
errors: .ascii "stderr ok\n"
pattern: .fill 4096,1,0xa5
.section .data
event: .long 1
       .quad 0x1122334455667788
.section .bss
.balign 16
returned: .skip 12
.balign 16
buffer: .skip 65536
.section .note.GNU-stack,"",@progbits

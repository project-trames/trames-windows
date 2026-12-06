.global _start
.text
_start:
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
    mov $1,%edx
    syscall
    cmp $-11,%rax
    jne fail
    mov $1,%eax
    mov $1,%edi
    lea waiting(%rip),%rsi
    mov $8,%edx
    syscall
    cmp $8,%rax
    jne fail
    mov $35,%eax
    lea delay(%rip),%rdi
    xor %esi,%esi
    syscall
    test %rax,%rax
    js fail
    mov $60,%eax
    xor %edi,%edi
    syscall
fail:
    mov $60,%eax
    mov $99,%edi
    syscall
.section .rodata
waiting: .ascii "waiting\n"
delay: .quad 0,50000000
.section .bss
buffer: .skip 1
.section .note.GNU-stack,"",@progbits

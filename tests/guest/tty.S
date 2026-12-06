// Native console -> original Linux PTY -> canonical UTF-8 input and final output.
.global _start
.text
_start:
    mov $16,%eax
    xor %edi,%edi
    mov $0x5401,%esi
    lea termios(%rip),%rdx
    syscall
    test %rax,%rax
    js fail
    mov $16,%eax
    xor %edi,%edi
    mov $0x5413,%esi
    lea size(%rip),%rdx
    syscall
    test %rax,%rax
    js fail
    cmpw $0,size(%rip)
    je fail
    cmpw $0,size+2(%rip)
    je fail
    xor %eax,%eax
    xor %edi,%edi
    lea input(%rip),%rsi
    mov $64,%edx
    syscall
    cmp $8,%rax
    jne fail
    movabs $0x0a809a9ff0adb8e4,%rax
    cmp %rax,input(%rip)
    jne fail
    mov $1,%eax
    mov $1,%edi
    lea output(%rip),%rsi
    mov $9,%edx
    syscall
    cmp $9,%rax
    jne fail
    mov $1,%eax
    mov $1,%edi
    lea output+9(%rip),%rsi
    mov $6,%edx
    syscall
    cmp $6,%rax
    jne fail
    mov $60,%eax
    xor %edi,%edi
    syscall
fail:
    mov $60,%eax
    mov $99,%edi
    syscall
.section .rodata
// Clear/home, Chinese split across writes, rocket, final incomplete UTF-8.
output: .ascii "\033[2J\033[H"
        .byte 0xe4,0xb8,0xad,0xf0,0x9f,0x9a,0x80,0xe4
.section .bss
.balign 16
termios: .skip 64
size: .skip 8
input: .skip 64
.section .note.GNU-stack,"",@progbits

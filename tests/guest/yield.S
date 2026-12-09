/* SPDX-License-Identifier: GPL-3.0-or-later */
.global _start
.text
_start:
    mov $4096, %r12d
loop:
    mov $24, %eax
    syscall
    test %rax, %rax
    jne failed
    dec %r12d
    jne loop
    xor %edi, %edi
    jmp done
failed:
    mov $1, %edi
done:
    mov $60, %eax
    syscall
    ud2

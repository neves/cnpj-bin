.text
.globl _start
.type _start, @function
_start:
    xor ebp, ebp
    mov r12, rsp
    mov r13, rdx
    .if {static_crt}
    jmp .Lstart_std
    .endif
    mov rdi, [r12]
    lea rsi, [r12 + 8]
    and rsp, -16
    call {offline}
    cmp eax, -1
    je .Lstart_std
    mov edi, eax
    mov eax, 60
    syscall
    ud2
.Lstart_std:
    mov rsp, r12
    mov r9, r13
    pop rsi
    mov rdx, rsp
    and rsp, -16
    push rax
    push rsp
    xor r8d, r8d
    xor ecx, ecx
    .if {static_crt}
    lea rdi, [rip + {static_main}]
    .else
    lea rdi, [rip + main]
    .endif
    call __libc_start_main
    ud2
.size _start, .-_start

.weak _init
.hidden _init
.type _init, @function
_init:
    ret
.weak _fini
.hidden _fini
.type _fini, @function
_fini:
    ret

.globl cnpj_rust_main
.hidden cnpj_rust_main
.type cnpj_rust_main, @function
cnpj_rust_main:
    jmp main
.size cnpj_rust_main, .-cnpj_rust_main

# Equivalentes aos stubs do crt1.o da GNU libc para ET_EXEC estático.
.if {non_pie}
.globl _dl_relocate_static_pie
.hidden _dl_relocate_static_pie
.type _dl_relocate_static_pie, @function
_dl_relocate_static_pie:
    ret
.size _dl_relocate_static_pie, .-_dl_relocate_static_pie
.globl _dl_relocate_static_pie_ifunc
.hidden _dl_relocate_static_pie_ifunc
.type _dl_relocate_static_pie_ifunc, @function
_dl_relocate_static_pie_ifunc:
    ret
.size _dl_relocate_static_pie_ifunc, .-_dl_relocate_static_pie_ifunc
.endif

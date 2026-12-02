.syntax unified
.arch armv7-a
.arm
.global _start
.type _start,%function
.text
_start:
    @ Linux EABI stack: argc, argv, envp.
    mov r8, sp
    ldr r9, [r8]
    add r10, r8, #4
    add r11, r10, r9, lsl #2
    add r11, r11, #4
    @ sh -c <embedded script> native-probe [original launch parameters]
    add r4, r9, #4
    sub sp, sp, r4, lsl #2
    ldr r0, =shell_path
    str r0, [sp]
    ldr r0, =shell_c
    str r0, [sp, #4]
    ldr r0, =script
    str r0, [sp, #8]
    ldr r0, =script_name
    str r0, [sp, #12]
    mov r4, #1
copy_args:
    cmp r4, r9
    bge args_done
    ldr r0, [r10, r4, lsl #2]
    add r5, r4, #3
    str r0, [sp, r5, lsl #2]
    add r4, r4, #1
    b copy_args
args_done:
    add r5, r9, #3
    mov r0, #0
    str r0, [sp, r5, lsl #2]
    ldr r0, =shell_path
    mov r1, sp
    mov r2, r11
    mov r7, #11
    svc #0
    mov r0, #126
    mov r7, #1
    svc #0
.size _start, .-_start
.ltorg
.section .rodata
shell_path: .asciz "/bin/sh"
shell_c: .asciz "-c"
script_name: .asciz "tvlauncher-native-entry"
script: .incbin "probe.sh"
.byte 0
.section .note.GNU-stack,"",%progbits

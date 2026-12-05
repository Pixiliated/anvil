    .text
    .globl halt
halt:
    hlt
    ret

    .globl cpu_id
cpu_id:
    xor %eax, %eax
    ret

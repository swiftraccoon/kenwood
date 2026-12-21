//! A made-up program for the main unit, for tests.

use tmd750_fw::release::FirmwareVersion;
use tmd750_fw::testing::Release;

/// Bytes of section 0 before the program.
const PROGRAM_OFFSET: usize = 0x100;

/// A program that answers the line `?` with four bytes: how often it has
/// started before, how many ticks of 10 ms it has counted, `0x55`, and the end
/// of the line. `?E` makes it ask for a new start. The count of starts is in
/// the flash, where it is stored when the supply goes.
pub(super) const ANSWERING: [u32; 139] = [
    // Vectors for system calls and interrupts, and a stack for each.
    0xE59F_01C4, // start: ldr r0, vectors
    0xE59F_11C4, // ldr r1, vector
    0xE580_1008, // str r1, [r0, #0x08]
    0xE580_1018, // str r1, [r0, #0x18]
    0xE28F_1090, // add r1, pc, #(call - here)
    0xE580_1028, // str r1, [r0, #0x28]
    0xE28F_1090, // add r1, pc, #(interrupt - here)
    0xE580_1038, // str r1, [r0, #0x38]
    0xE321_F0D2, // msr cpsr_c, #0xd2
    0xE280_DA01, // add sp, r0, #0x1000
    0xE321_F0D3, // msr cpsr_c, #0xd3
    0xE280_DA02, // add sp, r0, #0x2000
    0xE59F_019C, // ldr r0, controller
    0xE3A0_100A, // mov r1, #10
    0xE5C0_142B, // strb r1, [r0, #(0x400 + 43)]
    0xE5C0_1435, // strb r1, [r0, #(0x400 + 53)]
    0xE5C0_144A, // strb r1, [r0, #(0x400 + 74)]
    0xE3A0_102B, // mov r1, #43
    0xE580_1028, // str r1, [r0, #0x28]
    0xE3A0_1035, // mov r1, #53
    0xE580_1028, // str r1, [r0, #0x28]
    0xE3A0_104A, // mov r1, #74
    0xE580_1028, // str r1, [r0, #0x28]
    0xE3A0_1001, // mov r1, #1
    0xE580_1034, // str r1, [r0, #0x34]
    0xE580_1010, // str r1, [r0, #0x10]
    0xE59F_0168, // ldr r0, pins
    0xE3A0_1302, // mov r1, #0x08000000
    0xE580_102C, // str r1, [r0, #0x2c]
    0xE59F_0160, // ldr r0, timer
    0xE59F_1160, // ldr r1, period
    0xE580_1018, // str r1, [r0, #0x18]
    0xE580_1060, // str r1, [r0, #0x60]
    0xE59F_0158, // ldr r0, memory
    0xE1D0_70B0, // ldrh r7, [r0]
    0xE287_7001, // add r7, r7, #1
    0xE3C7_7801, // bic r7, r7, #0x10000
    0xE3A0_8000, // mov r8, #0
    0xE3A0_9000, // mov r9, #0
    0xEF00_0000, // svc 0
    0xE321_F053, // msr cpsr_c, #0x53
    0xEAFF_FFFE, // wait: b wait
    // A system call leaves its mark.
    0xE3A0_9055, // call: mov r9, #0x55
    0xE1B0_F00E, // movs pc, lr
    // An interrupt. The timer counts ticks.
    0xE59F_011C, // interrupt: ldr r0, controller
    0xE590_1904, // ldr r1, [r0, #0x904]
    0xE580_1024, // str r1, [r0, #0x24]
    0xE351_004A, // cmp r1, #74
    0x0288_8001, // addeq r8, r8, #1
    0x025E_F004, // subseq pc, lr, #4
    0xE351_002B, // cmp r1, #43
    0x0A00_0021, // beq supply_gone
    0xE59F_0110, // ldr r0, panel
    // Bytes from the panel. A question mark and one more byte are a command.
    0xE590_1014, // next: ldr r1, [r0, #0x14]
    0xE311_0001, // tst r1, #1
    0x025E_F004, // subseq pc, lr, #4
    0xE1A0_200A, // mov r2, r10
    0xE590_A000, // ldr r10, [r0]
    0xE352_003F, // cmp r2, #0x3f
    0x1AFF_FFF8, // bne next
    0xE35A_0045, // cmp r10, #0x45
    0x028F_2F47, // addeq r2, pc, #(start_again - here)
    0x0A00_0005, // beq send
    0xE35A_000D, // cmp r10, #0x0d
    0x1AFF_FFF3, // bne next
    0xE28F_20F0, // add r2, pc, #(answer - here)
    0xE5C2_7014, // strb r7, [r2, #20]
    0xE5C2_8015, // strb r8, [r2, #21]
    0xE5C2_9016, // strb r9, [r2, #22]
    // Send a message to the panel by DMA channel 13.
    0xE59F_30D0, // send: ldr r3, channel
    0xE59F_10D0, // ldr r1, options
    0xE583_1000, // str r1, [r3, #0x00]
    0xE583_2004, // str r2, [r3, #0x04]
    0xE59F_10C8, // ldr r1, one_by_one
    0xE583_1008, // str r1, [r3, #0x08]
    0xE583_000C, // str r0, [r3, #0x0c]
    0xE3A0_1001, // mov r1, #1
    0xE583_1010, // str r1, [r3, #0x10]
    0xE583_1018, // str r1, [r3, #0x18]
    0xE5D2_100E, // ldrb r1, [r2, #14]
    0xE281_1014, // add r1, r1, #20
    0xE583_101C, // str r1, [r3, #0x1c]
    0xE59F_30A8, // ldr r3, starter
    0xE3A0_1A02, // mov r1, #0x2000
    0xE583_1010, // str r1, [r3, #0x10]
    0xEAFF_FFDE, // b next
    // Without supply: erase the sector, then program the count of starts.
    0xE59F_0084, // supply_gone: ldr r0, memory
    0xE3A0_3206, // mov r3, #0x60000000
    0xE3A0_10AA, // mov r1, #0xaa
    0xE283_2EAA, // add r2, r3, #0xaa0
    0xE1C2_10BA, // strh r1, [r2, #0x0a]
    0xE3A0_1055, // mov r1, #0x55
    0xE283_2E55, // add r2, r3, #0x550
    0xE1C2_10B4, // strh r1, [r2, #0x04]
    0xE3A0_1080, // mov r1, #0x80
    0xE283_2EAA, // add r2, r3, #0xaa0
    0xE1C2_10BA, // strh r1, [r2, #0x0a]
    0xE3A0_10AA, // mov r1, #0xaa
    0xE1C2_10BA, // strh r1, [r2, #0x0a]
    0xE3A0_1055, // mov r1, #0x55
    0xE283_2E55, // add r2, r3, #0x550
    0xE1C2_10B4, // strh r1, [r2, #0x04]
    0xE3A0_1030, // mov r1, #0x30
    0xE1C0_10B0, // strh r1, [r0]
    0xE3A0_10AA, // mov r1, #0xaa
    0xE283_2EAA, // add r2, r3, #0xaa0
    0xE1C2_10BA, // strh r1, [r2, #0x0a]
    0xE3A0_1055, // mov r1, #0x55
    0xE283_2E55, // add r2, r3, #0x550
    0xE1C2_10B4, // strh r1, [r2, #0x04]
    0xE3A0_10A0, // mov r1, #0xa0
    0xE283_2EAA, // add r2, r3, #0xaa0
    0xE1C2_10BA, // strh r1, [r2, #0x0a]
    0xE1C0_70B0, // strh r7, [r0]
    0xEAFF_FFFE, // halt: b halt
    // Addresses and values.
    0xFFFF_0000, // vectors
    0xE59F_F018, // vector
    0xFFFE_E000, // controller
    0x01E2_6000, // pins
    0x01F0_C000, // timer
    0x000E_28FF, // period
    0x600A_0000, // memory
    0x01D0_C000, // panel
    0x01C0_41A0, // channel
    0x0010_D000, // options
    0x0001_0001, // one_by_one
    0x01C0_2000, // starter
    // The answer: count of starts, ticks and the mark of the system call.
    0x6461_6548, // "Head"
    0x0089_0009, // from 0x09 to 0x89
    0x0070_0401, // bytes for the computer
    0x0008_0000, // 8 bytes of data
    0x0000_0004, // 4 bytes for the computer
    0x0D00_0000, // three values and the end of the line
    0x6C69_6154, // "Tail"
    // The request for a new start.
    0x6461_6548, // "Head"
    0x0083_0003, // from 0x03 to 0x83
    0x0030_01D1, // a new start
    0x0000_0000, // no data
    0x6C69_6154, // "Tail"
];

/// A release whose deck image has sections of these lengths, with a program for
/// the ARM processor in section 0.
pub(super) fn release(lengths: [usize; 3], program: &[u32]) -> Release {
    let mut release = Release {
        sections: lengths.map(|length| vec![0; length]),
        entry: 0xC000_0100,
        ..Release::new(FirmwareVersion::V102)
    };
    let [code, ..] = &mut release.sections;
    let program = program.iter().flat_map(|word| word.to_le_bytes());
    for (target, byte) in code.iter_mut().skip(PROGRAM_OFFSET).zip(program) {
        *target = byte;
    }
    release
}

/* RP2350 (Pico 2). */
MEMORY {
    /* Code + data: the first 3072 KB. The last 1024 KB are the store (littlefs2,
       calc-fw-rp2350/src/lstore.rs). No linker section is placed in STORE, so code can never
       overlap it; the link fails if the image outgrows FLASH. */
    FLASH   : ORIGIN = 0x10000000, LENGTH = 3072K
    STORE   : ORIGIN = 0x10000000 + 3072K, LENGTH = 1024K
    RAM   : ORIGIN = 0x20000000, LENGTH = 512K
    /* SRAM8/9: declared, nothing linked; MPU region 1 guards them (src/mpu_table.rs). */
    SRAM8 : ORIGIN = 0x20080000, LENGTH = 4K
    SRAM9 : ORIGIN = 0x20081000, LENGTH = 4K
}

/* Lowest address the stack may use (MSPLIM = this + STACK_RESERVE, src/crash.rs). flip-link puts
   the stack at the START of RAM, growing down toward this address, with .data/.bss/heap/.uninit
   above it. Must be a literal equal to RAM's ORIGIN above (flip-link moves ORIGIN(RAM) up to the
   statics in its final link). */
_ram_origin = 0x20000000;

/* The firmware checks at boot that this equals lstore::REGION_OFFSET + XIP base. */
_store_start = ORIGIN(STORE);
_store_len = LENGTH(STORE);

SECTIONS {
    .start_block : ALIGN(4)
    {
        __start_block_addr = .;
        KEEP(*(.start_block));
        KEEP(*(.boot_info));
    } > FLASH
} INSERT AFTER .vector_table;

_stext = ADDR(.start_block) + SIZEOF(.start_block);

SECTIONS {
    .bi_entries : ALIGN(4)
    {
        __bi_entries_start = .;
        KEEP(*(.bi_entries));
        . = ALIGN(4);
        __bi_entries_end = .;
    } > FLASH
} INSERT AFTER .text;

SECTIONS {
    .end_block : ALIGN(4)
    {
        __end_block_addr = .;
        KEEP(*(.end_block));
    } > FLASH
} INSERT AFTER .uninit;

PROVIDE(start_to_end = __end_block_addr - __start_block_addr);
PROVIDE(end_to_start = __start_block_addr - __end_block_addr);

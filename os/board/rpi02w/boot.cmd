# RAUC U-Boot backend. 3 = committed, 2/1 = trial, 0 = exhausted.
# Never spend a retry on a normal ignition cycle. Persist a trial decrement
# before reading anything from that slot. The other slot remains committed.
if test -z "${BOOT_ORDER}"; then
    setenv BOOT_ORDER A B
    setenv BOOT_A_LEFT 3
    setenv BOOT_B_LEFT 3
fi
for slot in ${BOOT_ORDER}; do
    setenv left 0
    if test "${slot}" = A; then
        setenv part 2
        setenv left ${BOOT_A_LEFT}
    elif test "${slot}" = B; then
        setenv part 3
        setenv left ${BOOT_B_LEFT}
    fi
    setenv mode skip
    if test "${left}" = 3; then
        setenv mode stable
    elif test "${left}" = 2 || test "${left}" = 1; then
        if setexpr BOOT_${slot}_LEFT ${left} - 1 && saveenv; then
            setenv mode trial
        fi
    fi
    if test "${mode}" != skip; then
        # The firmware UART is for U-Boot. Keep Linux's console off the GPIO header.
        setenv bootargs "coherent_pool=1M 8250.nr_uarts=1 console=tty1 root=/dev/mmcblk0p${part} rootfstype=squashfs ro rootwait quiet loglevel=3 logo.nologo vt.global_cursor_default=0 panic=5 rauc.slot=${slot} tarmac.boot=${mode}"
        if test "${mode}" = stable; then
            setenv bootargs "${bootargs} watchdog.open_timeout=0"
        fi
        if sqfsload mmc 0:${part} 0x02000000 /boot/Image && sqfsload mmc 0:${part} 0x06000000 /boot/board.dtb; then
            # rpi_arm64 uses the firmware tree as its control FDT. Preserve
            # per-device identity in the slot tree without copying bootargs.
            setenv bt_src
            setenv pi_serial
            if fdt addr ${fdtcontroladdr}; then
                fdt get value pi_serial / serial-number
                if fdt get size bt_size bluetooth local-bd-address && test "${bt_size}" = 6; then
                    fdt get addr bt_src bluetooth local-bd-address
                fi
            fi
            fdt addr 0x06000000
            fdt resize 0x1000
            if test -n "${pi_serial}"; then
                fdt set / serial-number "${pi_serial}"
            fi
            if test -n "${bt_src}" && fdt get size bt_size bluetooth local-bd-address && test "${bt_size}" = 6; then
                if fdt get addr bt_dst bluetooth local-bd-address; then
                    cp.b ${bt_src} ${bt_dst} 6
                fi
            fi
            booti 0x02000000 - 0x06000000
        fi
        # Spend all persisted trials before Linux reports a fallback. A
        # transient read error must not leave a trial armed after recovery.
        if test "${mode}" = trial; then
            reset
        fi
    fi
done
reset

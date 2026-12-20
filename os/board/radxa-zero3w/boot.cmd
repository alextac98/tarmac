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
        setenv bootargs "console=ttyS2,1500000n8 root=/dev/mmcblk1p${part} rootfstype=squashfs ro rootwait loglevel=5 panic=5 rauc.slot=${slot} tarmac.boot=${mode}"
        if test "${mode}" = stable; then
            setenv bootargs "${bootargs} watchdog.open_timeout=0"
        fi
        if sqfsload mmc 1:${part} 0x02000000 /boot/Image && sqfsload mmc 1:${part} 0x06000000 /boot/board.dtb; then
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

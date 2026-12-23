# SPDX-License-Identifier: GPL-3.0-or-later
"""Open only Tarmac's Linux aa_bulk gadget, including Subaru discovery."""
from contextlib import contextmanager
import time

import usb.core
import usb.util

from head_unit import Radio

VENDOR, MTP, ACCESSORY = 0x18D1, 0x4EE1, 0x2D00


class DeviceError(OSError):
    """Setup guidance safe to show to the local browser."""


def devices(port=None):
    # Google's numeric IDs are shared with other phones. Never send an AOA
    # request or claim an interface based on those IDs alone.
    found = []
    unreadable = False
    for device in usb.core.find(find_all=True, idVendor=VENDOR):
        if device.idProduct not in (MTP, ACCESSORY):
            continue
        if port is not None and (device.idProduct != ACCESSORY or (device.bus, device.port_numbers) != port):
            continue
        try:
            if (device.product != "Tarmac" or device.manufacturer != "Tarmac"
                    or device.serial_number != "CATPLAY_AA_LAB_KERNEL_QUEUE"):
                continue
            if port is not None:
                # Re-enumeration may precede configuration or udev permissions.
                device.get_active_configuration()
        except (usb.core.USBError, ValueError):
            # PyUSB can turn a descriptor permission failure into a missing
            # language ID. An inaccessible phone mustn't hide a usable board.
            unreadable = True
            continue
        found.append(device)
    if not found and unreadable and port is None:
        raise DeviceError("Could not identify a USB device. Check the Tarmac USB permissions.")
    return found


def accessory(device):
    if device.idProduct == ACCESSORY:
        return device
    port = device.bus, device.port_numbers
    try:
        if bytes(device.ctrl_transfer(0xC0, 51, 0, 0, 2)) not in (b"\x01\0", b"\x02\0"):
            raise ValueError("Unknown USB accessory protocol")
        for index, text in enumerate((b"Tarmac", b"Android Auto", b"Head unit", b"1")):
            device.ctrl_transfer(0x40, 52, 0, index, text + b"\0")
        device.ctrl_transfer(0x40, 53, 0, 0)
    finally:
        usb.util.dispose_resources(device)
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        time.sleep(0.2)
        candidates = devices(port)
        if candidates:
            return candidates[0]
    raise DeviceError("Tarmac did not return in accessory mode. Check USB permissions and reconnect the cable.")


class Bulk:
    def __init__(self, device):
        interface = device.get_active_configuration()[0, 0]
        if interface.bInterfaceClass != 0xFF or interface.bInterfaceSubClass != 0xFF:
            raise ValueError("Expected Tarmac's accessory interface")
        endpoints = {usb.util.endpoint_direction(ep.bEndpointAddress): ep for ep in interface
                     if usb.util.endpoint_type(ep.bmAttributes) == usb.util.ENDPOINT_TYPE_BULK}
        if set(endpoints) != {usb.util.ENDPOINT_IN, usb.util.ENDPOINT_OUT}:
            raise ValueError("Missing USB bulk endpoints")
        usb.util.claim_interface(device, interface.bInterfaceNumber)
        self.source = endpoints[usb.util.ENDPOINT_IN]
        self.sink = endpoints[usb.util.ENDPOINT_OUT]

    def read(self, timeout):
        # A transfer ending at an exact 512-byte boundary has no short
        # packet. libusb returns those bytes at timeout, so poll in short
        # intervals even during setup and when reading large pictures.
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                return self.source.read(65536, timeout=15)
            except usb.core.USBTimeoutError:
                pass
        return b""

    def write(self, data):
        if self.sink.write(data, timeout=2000) != len(data):
            raise OSError("Incomplete USB write")


@contextmanager
def connected(certificate):
    found = devices()
    if not found:
        raise DeviceError("No Tarmac found. Connect the board’s USB data port to this computer.")
    if len(found) != 1:
        raise DeviceError("Connect only one Tarmac board.")
    device = accessory(found[0])
    try:
        yield Radio(Bulk(device), certificate)
    finally:
        usb.util.dispose_resources(device)

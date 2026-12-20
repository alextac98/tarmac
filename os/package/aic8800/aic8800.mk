# Radxa ships the SDIO driver with its kernel compatibility and firmware
# lookup fixes in the Debian patch series. Apply it in the published order.
AIC8800_VERSION = d0b8883ce132d1d80b81ba1677a62ddf1f1d2cd9
AIC8800_SITE = $(call github,radxa-pkg,aic8800,$(AIC8800_VERSION))
AIC8800_LICENSE = GPL-2.0
AIC8800_LICENSE_FILES = debian/copyright
AIC8800_MODULE_SUBDIRS = src/SDIO/driver_fw/driver/aic8800

define AIC8800_APPLY_SERIES
	cd $(@D) && while read -r patch; do \
		git apply --include='src/SDIO/*' --whitespace=nowarn "debian/patches/$$patch" || exit 1; \
	done < debian/patches/series
endef
AIC8800_POST_PATCH_HOOKS += AIC8800_APPLY_SERIES

define AIC8800_INSTALL_TARGET_CMDS
	$(INSTALL) -d $(TARGET_DIR)/lib/firmware/aic8800_fw/SDIO/aic8800D80
	$(INSTALL) -m 0644 $(@D)/src/SDIO/driver_fw/fw/aic8800D80/* \
		$(TARGET_DIR)/lib/firmware/aic8800_fw/SDIO/aic8800D80/
endef

$(eval $(kernel-module))
$(eval $(generic-package))

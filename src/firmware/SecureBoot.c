#include <Uefi.h>
#include <UefiSecureBoot.h>
#include <Guid/AuthenticatedVariableFormat.h>
#include <Guid/ImageAuthentication.h>
#include <Library/DebugLib.h>
#include <Library/QemuFwCfgLib.h>
#include <Library/SecureBootVariableLib.h>
#include <Library/UefiRuntimeServicesTableLib.h>

#include "SecureBootKeys.h"

EFI_STATUS EFIAPI ThufurSecureBoot(IN EFI_HANDLE ImageHandle,
                                   IN EFI_SYSTEM_TABLE *SystemTable)
{
    FIRMWARE_CONFIG_ITEM Item;
    UINTN Size;
    UINT8 Requested, SetupMode, Enabled;
    EFI_STATUS Status;

    Status = QemuFwCfgFindFile("opt/org.thufur/secure-boot", &Item, &Size);
    if (EFI_ERROR(Status) || Size != sizeof(Requested)) {
        return EFI_UNSUPPORTED;
    }
    QemuFwCfgSelectItem(Item);
    QemuFwCfgReadBytes(sizeof(Requested), &Requested);
    if (Requested > 1) {
        return EFI_INVALID_PARAMETER;
    }

    Status = GetSetupMode(&SetupMode);
    if (EFI_ERROR(Status)) {
        return Status;
    }
    if (Requested && SetupMode == SETUP_MODE) {
        UINT8 Mode = CUSTOM_SECURE_BOOT_MODE;
        EFI_STATUS Enrollment;
        // Enroll only on an unprovisioned VM; preserve guest-managed trust
        // keys.
        CONST SECURE_BOOT_PAYLOAD_INFO Keys = {
            L"Thufur", sizeof(mDb),  mDb,  sizeof(mDbx), mDbx, 0,
            NULL,      sizeof(mKek), mKek, sizeof(mPk),  mPk};
        // Match OVMF's enrollment flow, then restore authenticated key updates.
        Status = gRT->SetVariable(
            EFI_CUSTOM_MODE_NAME, &gEfiCustomModeEnableGuid,
            EFI_VARIABLE_NON_VOLATILE | EFI_VARIABLE_BOOTSERVICE_ACCESS,
            sizeof(Mode), &Mode);
        if (EFI_ERROR(Status)) {
            return Status;
        }
        Enrollment = SetSecureBootVariablesToDefault(&Keys);
        Mode = STANDARD_SECURE_BOOT_MODE;
        Status = gRT->SetVariable(
            EFI_CUSTOM_MODE_NAME, &gEfiCustomModeEnableGuid,
            EFI_VARIABLE_NON_VOLATILE | EFI_VARIABLE_BOOTSERVICE_ACCESS,
            sizeof(Mode), &Mode);
        if (EFI_ERROR(Enrollment)) {
            DEBUG((DEBUG_ERROR, "Thufur Secure Boot enrollment: %r\n",
                   Enrollment));
            return Enrollment;
        }
        if (EFI_ERROR(Status)) {
            return Status;
        }
    }

    Size = sizeof(Enabled);
    Status = gRT->GetVariable(EFI_SECURE_BOOT_ENABLE_NAME,
                              &gEfiSecureBootEnableDisableGuid, NULL, &Size,
                              &Enabled);
    if (Status == EFI_NOT_FOUND ||
        (!EFI_ERROR(Status) && Enabled != Requested)) {
        Status = gRT->SetVariable(
            EFI_SECURE_BOOT_ENABLE_NAME, &gEfiSecureBootEnableDisableGuid,
            EFI_VARIABLE_NON_VOLATILE | EFI_VARIABLE_BOOTSERVICE_ACCESS,
            sizeof(Requested), &Requested);
    }
    if (EFI_ERROR(Status)) {
        return Status;
    }
    // AuthVariableLib applies this control at initialization. Restart once when
    // changing it, before any OS loader can run with the previous policy.
    if (IsSecureBootEnabled() != (BOOLEAN)Requested) {
        gRT->ResetSystem(EfiResetCold, EFI_SUCCESS, 0, NULL);
        return EFI_DEVICE_ERROR;
    }
    return EFI_SUCCESS;
}

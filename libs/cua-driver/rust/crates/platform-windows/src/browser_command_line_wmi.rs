// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Query the same Win32_Process CommandLine property as the compatibility
//! PowerShell path without starting a shell for every browser bind.
//!
//! This uses documented local WMI and a per-proxy security blanket; it does
//! not change process-wide COM security or cache the target's arguments.

use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemContext, IWbemLocator, WbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
};

struct ComApartment;
impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

/// Runs on a blocking worker. The caller bounds worker concurrency and wait.
pub(super) fn query(pid: u32) -> Result<String, &'static str> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|_| "com_init")?;
        let _apartment = ComApartment;
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(|_| "locator")?;
        let empty = BSTR::new();
        let services = locator
            .ConnectServer(
                &BSTR::from("ROOT\\CIMV2"),
                &empty,
                &empty,
                &empty,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &empty,
                None::<&IWbemContext>,
            )
            .map_err(|_| "connect")?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .map_err(|_| "proxy")?;
        let query = BSTR::from(format!(
            "SELECT CommandLine FROM Win32_Process WHERE ProcessId = {pid}"
        ));
        let flags =
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
        let enumerator = services
            .ExecQuery(&BSTR::from("WQL"), &query, flags, None::<&IWbemContext>)
            .map_err(|_| "query")?;
        let mut objects: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0;
        enumerator
            .Next(2_000, &mut objects, &mut returned)
            .ok()
            .map_err(|_| "enumerate")?;
        if returned != 1 {
            return Err("missing_or_timeout");
        }
        let object = objects[0].take().ok_or("missing_object")?;
        let mut value = VARIANT::default();
        object
            .Get(w!("CommandLine"), 0, &mut value, None, None)
            .map_err(|_| "property")?;
        if value.vt() != VT_BSTR {
            return Err("not_string");
        }
        let line = BSTR::try_from(&value)
            .map_err(|_| "string_conversion")?
            .to_string();
        let line = line.trim().to_owned();
        if line.is_empty() || line.len() > 128 * 1024 {
            return Err("empty_or_oversize");
        }
        Ok(line)
    }
}

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NOT_FOUND};
use windows::Win32::NetworkManagement::IpHelper::{
    CreateUnicastIpAddressEntry, DeleteUnicastIpAddressEntry, FreeMibTable,
    GetUnicastIpAddressEntry, GetUnicastIpAddressTable, InitializeUnicastIpAddressEntry,
    MIB_UNICASTIPADDRESS_ROW, MIB_UNICASTIPADDRESS_TABLE,
};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Networking::WinSock::{IpDadStatePreferred, IpDadStateTentative, AF_UNSPEC};

use super::adapter::{check_win32, inet_addr_raw, interface_luid, sockaddr_inet};
use crate::error::{OsProxyError, RouteOperation};

const TUN_SOURCE_V4: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 254);
const TUN_SOURCE_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0xfe);
const ADDRESS_READY_TIMEOUT: Duration = Duration::from_secs(4);

pub(super) fn plan_tun_addresses(alias: &str, ipv6: bool) -> Result<Vec<IpAddr>, OsProxyError> {
    let luid = interface_luid(alias)?;
    let rows = unicast_table()?;
    let mut provisioned = Vec::new();
    let candidates = [
        Some(IpAddr::V4(TUN_SOURCE_V4)),
        ipv6.then_some(IpAddr::V6(TUN_SOURCE_V6)),
    ];
    for candidate in candidates.into_iter().flatten() {
        if rows.iter().any(|row| {
            same_interface(row, luid)
                && row.DadState == IpDadStatePreferred
                && !row.SkipAsSource
                && inet_addr_raw(&row.Address)
                    .is_some_and(|address| usable_for_family(address, candidate))
        }) {
            continue;
        }
        if rows
            .iter()
            .any(|row| inet_addr_raw(&row.Address) == Some(candidate))
        {
            return Err(OsProxyError::route(
                RouteOperation::Apply,
                format!("Wintun source address {candidate} is already in use"),
            ));
        }
        provisioned.push(candidate);
    }
    Ok(provisioned)
}

pub(super) fn install_tun_addresses(alias: &str, addresses: &[IpAddr]) -> Result<(), OsProxyError> {
    let luid = interface_luid(alias)?;
    for &address in addresses {
        let mut row = unicast_row(luid, address);
        // Windows 10 and later can use the address while duplicate detection runs.
        row.DadState = IpDadStatePreferred;
        let status = unsafe { CreateUnicastIpAddressEntry(&row) };
        check_win32(status, RouteOperation::Apply, "CreateUnicastIpAddressEntry")?;
        wait_until_preferred(row, address)?;
    }
    Ok(())
}

pub(super) fn remove_tun_addresses(alias: &str, addresses: &[IpAddr]) -> Result<(), OsProxyError> {
    let luid = interface_luid(alias)?;
    for &address in addresses {
        let row = unicast_row(luid, address);
        let status = unsafe { DeleteUnicastIpAddressEntry(&row) };
        if !matches!(status, ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND) {
            check_win32(
                status,
                RouteOperation::Restore,
                "DeleteUnicastIpAddressEntry",
            )?;
        }
    }
    Ok(())
}

fn unicast_row(luid: NET_LUID_LH, address: IpAddr) -> MIB_UNICASTIPADDRESS_ROW {
    let mut row = MIB_UNICASTIPADDRESS_ROW::default();
    unsafe { InitializeUnicastIpAddressEntry(&mut row) };
    row.InterfaceLuid = luid;
    row.Address = sockaddr_inet(address);
    row.OnLinkPrefixLength = if address.is_ipv4() { 32 } else { 128 };
    row
}

fn wait_until_preferred(
    mut row: MIB_UNICASTIPADDRESS_ROW,
    address: IpAddr,
) -> Result<(), OsProxyError> {
    let deadline = Instant::now() + ADDRESS_READY_TIMEOUT;
    loop {
        let status = unsafe { GetUnicastIpAddressEntry(&mut row) };
        check_win32(status, RouteOperation::Apply, "GetUnicastIpAddressEntry")?;
        if row.DadState == IpDadStatePreferred {
            return Ok(());
        }
        if row.DadState != IpDadStateTentative || Instant::now() >= deadline {
            return Err(OsProxyError::route(
                RouteOperation::Apply,
                format!("Wintun source address {address} is not usable"),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn unicast_table() -> Result<Vec<MIB_UNICASTIPADDRESS_ROW>, OsProxyError> {
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    let status = unsafe { GetUnicastIpAddressTable(AF_UNSPEC, &mut table) };
    check_win32(status, RouteOperation::Parse, "GetUnicastIpAddressTable")?;
    if table.is_null() {
        return Ok(Vec::new());
    }
    // Windows owns the variable-length table until FreeMibTable.
    let rows = unsafe {
        let table = &*table;
        std::slice::from_raw_parts(table.Table.as_ptr(), table.NumEntries as usize).to_vec()
    };
    unsafe { FreeMibTable(table.cast()) };
    Ok(rows)
}

fn same_interface(row: &MIB_UNICASTIPADDRESS_ROW, luid: NET_LUID_LH) -> bool {
    // Both LUIDs were filled by Windows.
    unsafe { row.InterfaceLuid.Value == luid.Value }
}

fn usable_for_family(address: IpAddr, candidate: IpAddr) -> bool {
    match (address, candidate) {
        (IpAddr::V4(address), IpAddr::V4(_)) => !address.is_link_local(),
        (IpAddr::V6(address), IpAddr::V6(_)) => !address.is_unicast_link_local(),
        _ => false,
    }
}

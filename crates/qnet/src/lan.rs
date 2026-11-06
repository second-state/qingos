//! 局域网组播的 socket（ADR 0029）：几个进程能绑同一个端口（开发机上一台机器起几只鸭子），自己发的自己也收得到，只在本网段。

use std::net::{Ipv4Addr, UdpSocket};

/// 绑 `port`，在 `iface`（网卡的地址）上加入组 `group`，发也从它出去。`iface` 是 0.0.0.0 时按路由选网卡。
/// 网卡还没起来（还没有到组播的路由）时加入会失败，过一会儿再试。
pub fn bind(group: Ipv4Addr, port: u16, iface: Ipv4Addr) -> std::io::Result<UdpSocket> {
    // SAFETY: 标准的 socket 选项调用；失败时关掉 fd。
    let sock = unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let one: libc::c_int = 1;
        for opt in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
            libc::setsockopt(fd, libc::SOL_SOCKET, opt, &one as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        }
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) < 0 {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(e);
        }
        use std::os::unix::io::FromRawFd;
        UdpSocket::from_raw_fd(fd)
    };
    sock.join_multicast_v4(&group, &iface)?;
    if !iface.is_unspecified() {
        use std::os::unix::io::AsRawFd;
        let addr = libc::in_addr { s_addr: u32::from(iface).to_be() };
        // SAFETY: 标准的 socket 选项调用。
        let r = unsafe {
            libc::setsockopt(sock.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MULTICAST_IF, &addr as *const _ as *const libc::c_void, std::mem::size_of::<libc::in_addr>() as libc::socklen_t)
        };
        if r < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    sock.set_multicast_loop_v4(true)?;
    sock.set_multicast_ttl_v4(1)?;
    Ok(sock)
}

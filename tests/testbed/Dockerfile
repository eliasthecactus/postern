# Real servers for the integration tests. Every login in here is a throwaway test value.
FROM alpine:3.25
RUN apk add --no-cache openssh-server-pam openssh-sftp-server openssh-client-default openssh-keygen \
      oath-toolkit-pam_oath busybox-extras tigervnc xrdp xorgxrdp xorg-server freerdp openbao \
      tinyproxy dante-server xterm font-misc-misc font-dejavu bash openssl htop tmux icewm xsetroot python3 sudo xclip fuse3
COPY entry.sh proxmox.py /
RUN chmod +x /entry.sh && /entry.sh prepare
EXPOSE 2201 2202 2203 2204 2301 5901 5902 3389 3390 1080 8888 8200 8006
CMD ["/entry.sh", "run"]
